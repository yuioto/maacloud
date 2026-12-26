//! Direct WebRTC, with a signed SDP exchange and local display policy.
mod ice;
mod video;

use super::display::Display;
use anyhow::{Context, Result, ensure};
use ice::Transport;
use serde_json::{Value, json};
use std::{
    fs,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender, TryRecvError},
    },
    thread,
    time::{Duration, Instant},
};
use str0m::{
    Event, IceConnectionState, Input, Output, Rtc, RtcConfig,
    change::SdpOffer,
    channel::{ChannelData, ChannelId},
    media::{MediaKind, MediaTime},
};
use video::{Command, Frame};

// A visible data channel is not itself a grant. Bind input to exactly one
// channel after validating both the signed request and local permissions.
#[derive(Default)]
struct Grant {
    control: bool,
    channel: Option<ChannelId>,
}

impl Grant {
    fn new(cfg: &Value, backend: &str, job: &Value) -> Result<Self> {
        let control = job["control"] == true;
        ensure!(
            !control
                || cfg["allow_control"] == true
                    && (backend != "x11" || cfg["x11"]["input"] == true),
            "input not permitted"
        );
        Ok(Self {
            control,
            channel: None,
        })
    }

    fn open(&mut self, id: ChannelId, label: &str) -> bool {
        if !self.control || self.channel.is_some() || label != "input" {
            return false;
        }
        self.channel = Some(id);
        true
    }

    fn accepts(&self, data: &ChannelData) -> bool {
        self.channel == Some(data.id) && !data.binary && data.data.len() <= 256
    }
}

fn offer(sdp: &str, control: bool) -> Result<SdpOffer> {
    ensure!(sdp.len() < 65536, "oversized SDP");
    let count = |kind: &str| sdp.lines().filter(|s| s.starts_with(kind)).count();
    let mut identities = sdp.lines().filter_map(|s| s.strip_prefix("a=fingerprint:"));
    let identity = identities.next().context("missing peer fingerprint")?;
    let app = count("m=application ");
    ensure!(
        count("m=video ") == 1
            && app <= 1
            && count("m=") == 1 + app
            && (!control || app == 1)
            && identity.starts_with("sha-256 ")
            && identities.all(|value| value == identity),
        "expected a fingerprint-bound video offer"
    );
    Ok(SdpOffer::from_sdp_string(sdp)?)
}

pub fn run(cfg: &Value, job: &Value, id: &str) -> Result<()> {
    ensure!(
        !id.is_empty()
            && id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')),
        "invalid session id"
    );
    let backend = cfg["video"].as_str().context("no local video backend")?;
    ensure!(
        matches!(backend, "adb" | "rrwl" | "x11"),
        "unsupported video backend"
    );
    let grant = Grant::new(cfg, backend, job)?;
    let control = grant.control;
    let offer = offer(job["sdp"].as_str().context("missing SDP")?, control)?;
    let stop = Arc::new(AtomicBool::new(false));
    for signal in [signal_hook::consts::SIGTERM, signal_hook::consts::SIGINT] {
        signal_hook::flag::register(signal, stop.clone())?;
    }
    let mut display = Display::open(cfg, backend)?;
    if control {
        display.guard_input()?;
    }
    let first = display.capture()?;
    let stun = cfg["stun"].as_str().filter(|s| !s.is_empty());
    let mut config = RtcConfig::new()
        .clear_codecs()
        .set_sctp_max_message_size(256)
        .set_fingerprint_verification(true)
        .set_ice_lite(stun.is_none());
    // Constrained baseline using non-interleaved packetization (FU-A).
    config
        .codec_config()
        .add_h264(108.into(), Some(109.into()), true, 0x42e01f);
    let mut rtc = config.build(Instant::now());
    let sockets = Transport::bind(&mut rtc, stun)?;
    let answer = rtc.sdp_api().accept_offer(offer)?.to_sdp_string();
    ensure!(
        answer.contains("H264/90000") && answer.contains("a=sendonly"),
        "browser must receive H264"
    );
    let tmp = format!("{id}.tmp");
    fs::write(
        &tmp,
        serde_json::to_vec(&json!({"sdp": answer, "control": control}))?,
    )?;
    fs::rename(tmp, format!("{id}.answer"))?;

    let (commands, input) = mpsc::sync_channel(64);
    let (output, frames) = mpsc::sync_channel(1);
    thread::scope(|scope| {
        let stopped = stop.clone();
        let worker = scope.spawn(move || {
            video::stream(display, first, backend != "adb", input, output, &stopped)
        });
        let result = session(&mut rtc, &sockets, grant, commands, frames, &stop);
        // Drop pending commands on disconnect, even during slow ADB capture.
        stop.store(true, Ordering::Release);
        let _ = rtc.close();
        while let Ok(Output::Transmit(packet)) = rtc.poll_output() {
            sockets.send(packet);
        }
        worker
            .join()
            .map_err(|_| anyhow::anyhow!("video thread failed"))??;
        result
    })
}

fn session(
    rtc: &mut Rtc,
    sockets: &Transport,
    mut grant: Grant,
    commands: SyncSender<Command>,
    frames: Receiver<Frame>,
    stop: &AtomicBool,
) -> Result<()> {
    let start = Instant::now();
    let mut video = None;
    let mut connected = false;
    while !stop.load(Ordering::Relaxed)
        && rtc.is_alive()
        && start.elapsed() < Duration::from_secs(300)
    {
        if (!connected || grant.control && grant.channel.is_none())
            && start.elapsed() > Duration::from_secs(20)
        {
            break;
        }
        let deadline = match rtc.poll_output()? {
            Output::Transmit(packet) => {
                sockets.send(packet);
                continue;
            }
            Output::Event(event) => {
                match event {
                    Event::Connected => {
                        connected = true;
                        commands.try_send(Command::Start)?;
                    }
                    Event::IceConnectionStateChange(IceConnectionState::Disconnected) => break,
                    Event::MediaAdded(m)
                        if m.kind == MediaKind::Video && m.direction.is_sending() =>
                    {
                        video = Some(m.mid)
                    }
                    Event::KeyframeRequest(_) if connected => {
                        commands.try_send(Command::KeyFrame)?
                    }
                    Event::ChannelOpen(id, label) if !grant.open(id, &label) => {
                        rtc.direct_api().close_data_channel(id)
                    }
                    Event::ChannelClose(id) if grant.channel == Some(id) => break,
                    Event::ChannelData(data) if connected && grant.accepts(&data) => {
                        commands.try_send(Command::Input(data.data))?;
                    }
                    _ => {}
                }
                continue;
            }
            Output::Timeout(t) => t,
        };
        if connected && let Some(mid) = video {
            match frames.try_recv() {
                Ok(frame) => {
                    let writer = rtc.writer(mid).context("video sender missing")?;
                    let pt = writer
                        .payload_params()
                        .next()
                        .context("no negotiated H264")?
                        .pt();
                    let time =
                        MediaTime::from_micros(frame.at.duration_since(start).as_micros() as u64);
                    writer.write(pt, frame.at, time, frame.data)?;
                    continue;
                }
                Err(TryRecvError::Disconnected) => break,
                Err(TryRecvError::Empty) => {}
            }
        }
        let now = Instant::now();
        if now >= deadline {
            rtc.handle_input(Input::Timeout(now))?;
        } else if !sockets.receive(rtc)? {
            thread::sleep((deadline - now).min(Duration::from_millis(4)));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_authorized_channel_may_send_small_text_events() {
        let mut rtc = Rtc::new(Instant::now());
        let mut changes = rtc.sdp_api();
        let id = changes.add_channel("input".into());
        let other = changes.add_channel("input".into());
        let job = json!({"control":true});
        let cfg = json!({"allow_control":true});
        assert!(Grant::new(&cfg, "x11", &job).is_err());
        assert!(Grant::new(&json!({}), "rrwl", &job).is_err());
        let mut viewer = Grant::new(&cfg, "rrwl", &json!({"control":false})).unwrap();
        let mut editor = Grant::new(&cfg, "rrwl", &job).unwrap();
        let mut msg = ChannelData {
            id,
            binary: false,
            data: br#"{"type":"release"}"#.to_vec(),
        };
        assert!(!viewer.open(id, "input"));
        assert!(!viewer.accepts(&msg));
        assert!(!editor.open(id, "other"));
        assert!(!editor.accepts(&msg));
        assert!(editor.open(id, "input"));
        assert!(editor.accepts(&msg));
        assert!(!editor.open(other, "input"));
        msg.id = other;
        assert!(!editor.accepts(&msg));
        msg.id = id;
        msg.binary = true;
        assert!(!editor.accepts(&msg));
        msg.binary = false;
        msg.data.resize(257, 0);
        assert!(!editor.accepts(&msg));
    }

    #[test]
    fn reject_missing_peer_identity_or_control_channel() {
        let mut rtc = Rtc::new(Instant::now());
        let mut changes = rtc.sdp_api();
        changes.add_media(
            MediaKind::Video,
            str0m::media::Direction::RecvOnly,
            None,
            None,
            None,
        );
        let sdp = changes.apply().unwrap().0.to_sdp_string();
        assert!(offer(&sdp, false).is_ok());
        assert!(offer(&sdp, true).is_err());
        let no_identity = sdp
            .lines()
            .filter(|s| !s.starts_with("a=fingerprint:"))
            .collect::<Vec<_>>()
            .join("\r\n");
        assert!(offer(&no_identity, false).is_err());
        let inconsistent = format!("{sdp}a=fingerprint:sha-256 00:11\r\n");
        assert!(offer(&inconsistent, false).is_err());
    }
}
