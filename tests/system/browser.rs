//! A real WebRTC connection to a private rrwl window and a synthetic phone.
#[path = "forms.rs"]
mod forms;

use super::{
    adb,
    chrome::Chrome,
    seat::Seat,
    service::{Node, Process, exe, provision, until},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    env, fs,
    net::TcpListener,
    path::Path,
    process::Command,
    thread,
    time::{Duration, Instant},
};

fn status(page: &mut Chrome) -> Result<Value> {
    page.eval("call({action:'status'})")
}

fn take_over(page: &mut Chrome, seat: &Seat) -> Result<()> {
    page.select("#engine", "maafw")?;
    page.wait("!!document.querySelector('#choices select')")?;
    page.click("#start")?;
    page.wait("$('runs').innerText.includes('Completed')")?;
    ensure!(page.eval("$('runs').innerText.includes('maafw · Click')")? == true);
    page.click("#runs button")?;
    page.wait("$('log').textContent.includes('completed Inspect')")?;
    page.click("#hide")?;

    page.select("#engine", "mock")?;
    page.select("#params", r#"{"seconds":90}"#)?;
    page.click("#start")?;
    page.wait("$('runs').innerText.includes('Running')")?;
    // The next plan must not slip between cancellation and taking the seat.
    page.eval(
        "call({action:'schedule',first:Math.floor(Date.now()/1000)+2,
                 job:{action:'start',engine:'mock',seconds:0.1}})",
    )?;
    thread::sleep(Duration::from_millis(2200));
    page.confirm_next();
    page.click("#control")?;
    page.wait("channel?.readyState==='open' && screenVideo.videoWidth===1280 && screenVideo.videoHeight===720")?;
    let node = status(page)?;
    assert_eq!(node["runs"][0]["state"], "cancelled");
    assert_eq!(node["busy"], true);
    assert_eq!(node["plans"][0]["remaining"], 1);
    assert_eq!(node["session_id"], page.eval("session")?);
    page.wait("$('runs').innerText.includes('Stopped') && $('start').disabled")?;
    page.click_element("screenVideo", true)?;
    page.key("KeyA", true)?;
    thread::sleep(Duration::from_millis(400));
    ensure!(!seat.key("down")?, "remote key was not held");
    // Hold the signed disconnect acknowledgement after closing the browser
    // peer. Controls must remain unavailable while the worker releases input.
    page.eval(
        "(()=>{
        const original=window.fetch;
        window.fetch=async(url,options)=>{
            const reply=await original(url,options);
            if (url==='/node/home' && JSON.parse(options.body).action==='disconnect') {
                window.fetch=original;
                await new Promise(resolve=>{window.released=resolve});
            }
            return reply;
        };
    })()",
    )?;
    page.click("#disconnect")?;
    page.wait("!!window.released")?;
    ensure!(page.eval("$('view').disabled && $('start').disabled && $('control').disabled && $('nodes').disabled")?==true);
    page.eval("window.released()")?;
    page.wait("!$('view').disabled")?;
    until(5, || Ok(seat.key("down")?.then_some(())))?;
    ensure!(seat.key("up")?, "remote key did not release");
    page.key("KeyA", false)?;
    let node = until(8, || {
        let node = status(page)?;
        Ok((node["runs"][0]["state"] == "succeeded").then_some(node))
    })?;
    assert_eq!(node["session_id"], Value::Null);
    assert_eq!(node["plans"][0]["remaining"], 0);
    assert_eq!(node["plans"][0]["last"], node["runs"][0]["id"]);
    println!("720p video, atomic handover and deferred schedule passed");
    Ok(())
}

fn expiry(page: &mut Chrome, seat: &Seat) -> Result<()> {
    page.click("#control")?;
    page.wait("channel?.readyState==='open' && screenVideo.videoWidth===1280")?;
    page.eval("screenVideo.focus()")?;
    page.key("KeyA", true)?;
    thread::sleep(Duration::from_millis(400));
    ensure!(!seat.key("down")?, "key was not held");
    let started = Instant::now();
    let mut decoded = 0;
    println!("Waiting for the signed five-minute grant to expire");
    for _ in 0..14 {
        thread::sleep(Duration::from_secs(20));
        let frames = page
            .eval("screenVideo.getVideoPlaybackQuality().totalVideoFrames")?
            .as_u64()
            .context("missing frame count")?;
        ensure!(frames > decoded, "video stalled before expiry");
        decoded = frames;
        ensure!(page.eval("channel?.readyState==='open'")? == true);
        println!(
            "Decoded {frames} frames after {:.1}s",
            started.elapsed().as_secs_f32()
        );
    }
    // A browser that never sends disconnect must still relinquish the seat.
    thread::sleep(Duration::from_secs(15));
    until(10, || Ok(seat.key("down")?.then_some(())))?;
    let released = started.elapsed().as_secs_f32();
    ensure!(seat.key("up")?);
    ensure!(
        (290.0..305.0).contains(&released),
        "key released at {released}s"
    );
    page.wait("call({action:'status'}).then(s=>!s.busy && s.session_id===null)")?;
    page.wait_for(30, "!$('view').disabled && !peer && !manual && !channel")?;
    let elapsed = started.elapsed().as_secs_f32();
    ensure!(
        (290.0..340.0).contains(&elapsed),
        "browser released at {elapsed}s"
    );
    page.key("KeyA", false)?;
    println!(
        "Node released input after {released:.1}s and browser disconnected after {elapsed:.1}s"
    );
    Ok(())
}

fn switch_nodes(page: &mut Chrome) -> Result<()> {
    // Hold only the first answer. The home agent already owns the seat.
    page.eval(
        "(()=>{
        const fetch=window.fetch;
        window.fetch=async(url,options)=>{
            const answer=await fetch(url,options);
            if(url==='/node/home' && JSON.parse(options.body).action==='offer'){
                window.fetch=fetch;
                await new Promise(resolve=>{window.resumeAnswer=resolve});
            }
            return answer;
        };
    })()",
    )?;
    page.click("#control")?;
    page.wait("!!window.resumeAnswer")?;
    assert_eq!(status(page)?["busy"], true);
    page.click("#disconnect")?;
    page.select("#nodes", "phone")?;
    page.wait("capabilities?.controller==='ADB'")?;
    page.click("#view")?;
    page.wait("peer?.connectionState==='connected' && screenVideo.videoWidth===1280")?;
    page.eval("window.resumeAnswer()")?;
    page.wait_for(
        5,
        "post('/node/home',{action:'status'}).then(h=>h.ok && !h.data.busy)",
    )?;
    ensure!(
        page.eval("peer?.connectionState==='connected'")? == true,
        "late offer closed new peer"
    );

    // Another authenticated client may close the seat before ICE disconnects.
    page.eval("call({action:'disconnect',id:session})")?;
    page.eval("refresh()")?;
    page.wait_for(4, "!$('view').disabled && !peer && !session && !channel")?;
    ensure!(page.eval("!$('runs').innerText.includes('Completed')")? == true);
    println!("Cancelled offer across nodes and authenticated refresh passed");
    Ok(())
}

#[test]
#[ignore = "requires rrwl, Zenity, Chrome and MAAFW_BINARY_PATH"]
fn browser() -> Result<()> {
    let tmp = crate::dir::private()?;
    let dir = tmp.path();
    let seat = Seat::new(dir)?;
    let phone = provision(dir, "phone")?;
    let mut cfg = adb::setup(&phone)?;
    cfg["video"] = "adb".into();
    cfg["allow_control"] = true.into();
    // The UI can compose and schedule classic tasks, but has no real game.
    cfg["maa"] = json!(phone);
    cfg["maa_tasks"] = json!(["Fight", "Award", "StartUp", "Mall", "Infrast"]);
    fs::write(phone.join("local.json"), serde_json::to_vec(&cfg)?)?;

    let home = Node::new(dir, "home")?;
    let local = json!({
        "video":"rrwl","allow_control":true,"backend":"rrwl","controller":"Desktop",
        "project":Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixture"),
        "socket":seat.socket(),"wait_ready_seconds":5
    });
    fs::write(home.local.join("local.json"), serde_json::to_vec(&local)?)?;
    let _home = home.start()?;
    let other = Process::start(
        Command::new(exe())
            .arg("agent")
            .arg(home.url())
            .arg(dir.join("agent/phone.secret.json")),
    )?;
    ensure!(other.line("Agent ")?.ends_with(" ready"));
    let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
    let ui = Process::start(
        Command::new(exe())
            .arg("ui")
            .arg(home.url())
            .arg(dir.join("client"))
            .arg(port.to_string()),
    )?;
    let address = ui.line("Open http://127.0.0.1:")?;
    let mut page = Chrome::open(address.trim_start_matches("Open ").trim())?;
    page.wait("$('online').classList.contains('ok') && selected==='home'")?;
    take_over(&mut page, &seat)?;
    if env::var("MAACLOUD_MEDIA_EXPIRY").as_deref() == Ok("1") {
        expiry(&mut page, &seat)?;
    }
    switch_nodes(&mut page)?;
    forms::classic(&mut page)?;
    forms::project(&mut page, &phone.join("commands"))?;
    page.viewport(390, 844)?;
    let review = page.eval(
        r#"(() => {
        const incident = {engine:'maa',kind:'failed',raised:120};
        showIncidents({incidents:[
          {...incident,phase:'scale_mismatch'},
          {...incident,phase:'startup',actor:'responder',decision:'review_network'}
        ]});
        const message = $('incidents').innerText;
        return message.includes('UI scale to 100%') && message.includes('Possible network error')
          && document.body.scrollWidth <= innerWidth;
    })()"#,
    )?;
    assert_eq!(review, true);
    page.eval("call({action:'start',engine:'mock',seconds:20,timeout:1})")?;
    page.wait("refresh().then(()=>!$('incidentBox').hidden && $('incidents').innerText.includes('Timed out'))")?;
    ensure!(page.eval("document.body.scrollWidth <= innerWidth")? == true);
    page.click("#incidents .row button:last-child")?;
    page.wait("$('incidentBox').hidden")?;
    assert_eq!(status(&mut page)?["runs"][0]["state"], "timed_out");
    Ok(())
}
