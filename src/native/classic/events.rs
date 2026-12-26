//! Summarize v6.17.5 callbacks without writing raw details, task parameters or user data.
use crate::native::progress;
use anyhow::{Result, bail};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    io::{self, Write},
    sync::{Condvar, Mutex, MutexGuard},
    time::Duration,
};

const FAILED: &str = "MaaCore did not report success";
const CHAINS: &[&str] = &[
    "StartUp",
    "CloseDown",
    "Fight",
    "Mall",
    "Recruit",
    "Infrast",
    "Award",
    "Roguelike",
    "Copilot",
    "SSSCopilot",
    "ParadoxCopilot",
    "Depot",
    "OperBox",
    "Reclamation",
    "Custom",
    "SingleStep",
    "VideoRecognition",
    "Debug",
];
const ROOMS: &[&str] = &[
    "Mfg",
    "Trade",
    "Power",
    "Control",
    "Reception",
    "Office",
    "Dorm",
    "Processing",
    "Training",
];

fn label(chain: &str, task: &str) -> Option<&'static str> {
    Some(match (chain, task) {
        ("Fight", "CloudEnable") => "clicked Auto-Deploy",
        ("Fight", "CloudChecked") => "detected the Auto-Deploy check mark",
        ("Fight", "UsePrts-AnnihilationSuccess") => "detected the Annihilation skip indicator",
        ("Fight", "CloudConfirm") => "clicked Confirm to use the proxy ticket",
        ("Fight", "StoneConfirm") => "completed the Originium confirmation step",
        ("Mall", "StartToVisit") => "clicked Visit Friends",
        ("Mall", "VisitLimited") => "detected the visit limit message",
        ("Mall", "CollectCredit") => "clicked Collect Credit",
        ("Award", "DailyTask") => "clicked Daily Missions",
        ("Award", "WeeklyTask") => "clicked Weekly Missions",
        ("Award", "ReceiveAward") => "clicked Collect All",
        _ => return None,
    })
}

#[derive(Default)]
struct State {
    complete: bool,
    failure: Option<&'static str>,
    halted: bool,
    at_limit: Option<bool>,
    pending: Option<BTreeSet<(&'static str, u64)>>,
}

impl State {
    fn record(&mut self, code: i32, raw: &[u8], log: &mut impl Write) {
        if matches!(code, 10002 | 20002) {
            progress::step();
        }
        match code {
            3 => self.complete = true,
            0 | 1 | 10000 | 10004 => {
                self.failure.get_or_insert(FAILED);
            }
            10001 | 10002 | 20001..=20003 => (),
            _ => return,
        }
        if code < 20000 {
            let _ = writeln!(log, "MaaCore event {code}");
        }
        if code < 10000 {
            return;
        }
        if let Ok(event) = serde_json::from_slice::<Value>(raw)
            && let Some(reason) = self.summary(code, &event, log)
        {
            self.failure.get_or_insert(reason);
            self.halted = true;
        }
    }

    fn summary(&mut self, code: i32, event: &Value, log: &mut impl Write) -> Option<&'static str> {
        let chain = event["taskchain"].as_str().filter(|s| CHAINS.contains(s))?;
        if code < 20000 {
            if chain == "Infrast"
                && let Some(rooms) = &mut self.pending
            {
                if code == 10001 {
                    rooms.clear();
                } else if code == 10002 && !rooms.is_empty() {
                    progress::phase("staffing_conflict");
                    for (name, index) in rooms.iter() {
                        let _ = writeln!(
                            log,
                            "MaaCore Infrast {name} {} received no shift confirmation",
                            index + 1
                        );
                    }
                    return Some(
                        "A production facility is missing shift confirmation. Check the base overview",
                    );
                }
            }
            let status = match code {
                10000 => "failed",
                10001 => "started",
                10002 => "completed",
                10004 => "stopped",
                _ => return None,
            };
            let _ = writeln!(log, "MaaCore {chain} {status}");
            return None;
        }
        let data = &event["details"];
        if code == 20003 && chain == "Fight" {
            fight_info(event["what"].as_str()?, data, log);
            return None;
        }
        let sub = event["subtask"].as_str()?;
        if sub == "ProcessTask" && code != 20003 {
            let task = data["task"].as_str()?;
            match (chain, task) {
                ("Infrast", "InfrastDormDoubleConfirmButton") if self.pending.is_some() => {
                    progress::phase("staffing_conflict");
                    let _ = writeln!(
                        log,
                        "MaaCore Infrast blocked a second confirmation due to a staffing conflict"
                    );
                    return Some(
                        "A staffing conflict stopped the shift change. Check the base before continuing",
                    );
                }
                ("Fight", "FightMissionFailed" | "FightMissionFailedAndStop") => {
                    progress::phase("battle_failed");
                    let _ = writeln!(log, "MaaCore Fight Battle failed");
                    return Some("Battle failed. Check Auto-Deploy and the battle log");
                }
                ("Fight", "PrtsErrorConfirm") if self.at_limit.is_some() => {
                    progress::phase("auto_deploy");
                    return Some("Auto-Deploy error. Check the battle status");
                }
                ("Fight", "CloudRepeatStop") if self.at_limit == Some(false) => {
                    progress::phase("auto_deploy");
                    return Some(
                        "Auto-Deploy indicator was not confirmed after battle. Further battles stopped",
                    );
                }
                ("Fight", "StartButton1") if code == 20002 && self.at_limit.is_some() => {
                    self.at_limit = Some(
                        data["exec_times"]
                            .as_u64()
                            .is_some_and(|n| n > 0 && Some(n) == data["max_times"].as_u64()),
                    );
                }
                _ => (),
            }
            if code == 20002
                && let Some(text) = label(chain, task)
            {
                let _ = writeln!(log, "MaaCore {chain} {text}");
            }
        } else if chain == "Infrast" {
            let name = data["facility"].as_str()?;
            let room = *ROOMS.iter().find(|&&r| r == name)?;
            if sub != format!("Infrast{room}Task") {
                return None;
            }
            if code == 20002 {
                let _ = writeln!(log, "MaaCore Infrast {room} completed the facility step");
            } else if code == 20003 {
                let index = data["index"].as_u64().filter(|&i| i < 99)?;
                let entered = match event["what"].as_str()? {
                    "EnterFacility" => true,
                    "InfrastConfirmButton" => false,
                    _ => return None,
                };
                if matches!(room, "Mfg" | "Trade")
                    && let Some(rooms) = &mut self.pending
                {
                    if entered {
                        rooms.insert((room, index));
                    } else {
                        rooms.remove(&(room, index));
                    }
                }
                let status = if entered {
                    "entered the facility"
                } else {
                    "completed the shift confirmation step"
                };
                let _ = writeln!(log, "MaaCore Infrast {room} {} {status}", index + 1);
            }
        }
        None
    }
}

fn fight_info(what: &str, data: &Value, log: &mut impl Write) {
    match what {
        "SanityBeforeStage" => {
            if let (Some(current @ 0..=9999), Some(limit @ 1..=999)) =
                (data["current_sanity"].as_u64(), data["max_sanity"].as_u64())
            {
                let _ = writeln!(log, "MaaCore Fight Sanity before battle {current}/{limit}");
            }
        }
        "UseMedicine" => {
            if let Some(count @ 1..=9999) = data["count"].as_u64() {
                let _ = writeln!(log, "MaaCore Fight Sanity potions used {count}");
            }
        }
        "StageDrops" => {
            if let Some(times @ 1..=99) = data["cur_times"].as_u64() {
                let _ = writeln!(log, "MaaCore Fight battles completed in this batch {times}");
            }
            if let Some([a, b]) = data["annihilation_weekly_process"]
                .as_array()
                .map(Vec::as_slice)
                && let (Some(current), Some(limit @ 1..=9999)) = (a.as_u64(), b.as_u64())
                && current <= limit
            {
                let suffix = if current == limit {
                    " limit reached"
                } else {
                    ""
                };
                let _ = writeln!(
                    log,
                    "MaaCore Fight weekly Annihilation progress {current}/{limit}{suffix}"
                );
            }
        }
        _ => (),
    }
}

/// A callback may finish after AsstRunning turns false. Wait for explicit success.
pub(super) struct Events {
    state: Mutex<State>,
    changed: Condvar,
}

impl Events {
    pub fn new(guard_fight: bool, guard_rooms: bool) -> Self {
        Self {
            state: Mutex::new(State {
                at_limit: guard_fight.then_some(false),
                pending: guard_rooms.then(BTreeSet::new),
                ..State::default()
            }),
            changed: Condvar::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn receive(&self, code: i32, raw: &[u8]) {
        self.lock().record(code, raw, &mut io::stdout().lock());
        self.changed.notify_all();
    }

    pub fn abort(&self) {
        let mut state = self.lock();
        state.failure.get_or_insert(FAILED);
        state.halted = true;
        self.changed.notify_all();
    }

    pub fn begin(&self) -> Result<()> {
        let mut state = self.lock();
        if let Some(reason) = state.failure {
            bail!("{reason}");
        }
        state.complete = false;
        if let Some(limit) = &mut state.at_limit {
            *limit = false;
        }
        Ok(())
    }

    fn wait(&self, duration: Duration, finished: bool) -> MutexGuard<'_, State> {
        self.changed
            .wait_timeout_while(self.lock(), duration, |s| {
                !s.halted && !(finished && (s.complete || s.failure.is_some()))
            })
            .unwrap_or_else(|e| e.into_inner())
            .0
    }

    pub fn poll(&self) -> Result<()> {
        let state = self.wait(Duration::from_millis(200), false);
        if state.halted {
            bail!("{}", state.failure.unwrap_or(FAILED));
        }
        Ok(())
    }

    pub fn finish(&self, wake: bool) -> Result<()> {
        let state = self.wait(Duration::from_secs(2), true);
        if !state.complete || state.failure.is_some() {
            if wake {
                bail!(
                    "Startup failed. Check the login status and pop-ups. No further steps were sent"
                );
            }
            bail!("{}", state.failure.unwrap_or(FAILED));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn log(state: &mut State, code: i32, v: Value) -> String {
        let mut bytes = vec![];
        state.record(code, &serde_json::to_vec(&v).unwrap(), &mut bytes);
        String::from_utf8(bytes).unwrap()
    }

    fn lines(code: i32, v: Value) -> String {
        log(&mut State::default(), code, v)
    }

    fn step(chain: &str, task: &str) -> Value {
        json!({"taskchain":chain,"subtask":"ProcessTask","details":{"task":task,"name":"PRIVATE"}})
    }

    #[test]
    fn retain_numbers_but_never_echo_unknown_names_or_raw_details() {
        for (code, label) in [
            (10000, "failed"),
            (10001, "started"),
            (10002, "completed"),
            (10004, "stopped"),
        ] {
            let event =
                json!({"taskchain":"Recruit","details":{"uid":987654321,"nickname":"PRIVATE"}});
            assert_eq!(
                lines(code, event),
                format!("MaaCore event {code}\nMaaCore Recruit {label}\n")
            );
            assert_eq!(
                lines(code, json!({"taskchain":"PRIVATE\nFight"})),
                format!("MaaCore event {code}\n")
            );
        }
        assert_eq!(
            lines(3, json!({"finished_tasks":["PRIVATE"]})),
            "MaaCore event 3\n"
        );
        for raw in [b"[".as_slice(), b"\xff", b"[]", br#"{"taskchain":[]}"#] {
            let mut output = vec![];
            State::default().record(20003, raw, &mut output);
            assert!(output.is_empty());
        }
    }

    #[test]
    fn bounded_counts_and_progress() {
        let info = |what: &str, details| {
            lines(
                20003,
                json!({"taskchain":"Fight","what":what,"details":details}),
            )
        };
        assert_eq!(
            info(
                "StageDrops",
                json!({"cur_times":6,"annihilation_weekly_process":[1200,1800],"drops":["PRIVATE"]})
            ),
            "MaaCore Fight battles completed in this batch 6\nMaaCore Fight weekly Annihilation progress 1200/1800\n"
        );
        assert_eq!(
            info(
                "StageDrops",
                json!({"annihilation_weekly_process":[1800,1800]})
            ),
            "MaaCore Fight weekly Annihilation progress 1800/1800 limit reached\n"
        );
        assert_eq!(
            info(
                "SanityBeforeStage",
                json!({"current_sanity":210,"max_sanity":206,"report_time":"PRIVATE"})
            ),
            "MaaCore Fight Sanity before battle 210/206\n"
        );
        assert_eq!(
            info("UseMedicine", json!({"count":2})),
            "MaaCore Fight Sanity potions used 2\n"
        );
        for bad in json!([true, false, 987654321, -1, 1.0, "PRIVATE", {}, null])
            .as_array()
            .unwrap()
        {
            assert_eq!(
                info(
                    "StageDrops",
                    json!({"cur_times":bad,"annihilation_weekly_process":[bad,bad]})
                ),
                ""
            );
            assert_eq!(info("UseMedicine", json!({"count":bad})), "");
            assert_eq!(
                info(
                    "SanityBeforeStage",
                    json!({"current_sanity":bad,"max_sanity":206})
                ),
                ""
            );
        }
    }

    #[test]
    fn log_only_selected_completed_steps_in_the_expected_chain() {
        for (chain, task, message) in [
            (
                "Fight",
                "CloudChecked",
                "detected the Auto-Deploy check mark",
            ),
            (
                "Fight",
                "StoneConfirm",
                "completed the Originium confirmation step",
            ),
            ("Mall", "CollectCredit", "clicked Collect Credit"),
            ("Award", "ReceiveAward", "clicked Collect All"),
        ] {
            assert_eq!(lines(20001, step(chain, task)), "");
            assert_eq!(
                lines(20002, step(chain, task)),
                format!("MaaCore {chain} {message}\n")
            );
            assert_eq!(lines(20002, step("Custom", task)), "");
            assert_eq!(lines(20002, step(chain, "PRIVATE")), "");
        }
    }

    #[test]
    fn only_auto_shifts_require_confirmed_production_rooms() {
        let room = |name: &str, action: &str| {
            json!({
                "taskchain":"Infrast","subtask": format!("Infrast{name}Task"),"what":action,
                "details":{"facility":name,"index":0,"operators":["PRIVATE"]}
            })
        };
        let mut state = State {
            pending: Some(BTreeSet::new()),
            ..State::default()
        };
        log(&mut state, 20003, room("Mfg", "EnterFacility"));
        log(&mut state, 20003, room("Trade", "EnterFacility"));
        log(&mut state, 20003, room("Power", "EnterFacility"));
        assert_eq!(
            log(&mut state, 20003, room("Mfg", "InfrastConfirmButton")),
            "MaaCore Infrast Mfg 1 completed the shift confirmation step\n"
        );
        let complete = json!({"taskchain":"Infrast"});
        let out = log(&mut state, 10002, complete.clone());
        assert_eq!(
            out,
            "MaaCore event 10002\nMaaCore Infrast Trade 1 received no shift confirmation\n"
        );
        assert!(
            state
                .failure
                .unwrap()
                .contains("missing shift confirmation")
        );
        log(&mut state, 10001, complete);
        assert!(state.pending.unwrap().is_empty());
        let mut invalid = room("Mfg", "EnterFacility");
        invalid["subtask"] = "InfrastTradeTask".into();
        assert_eq!(lines(20003, invalid), "");
        let conflict = step("Infrast", "InfrastDormDoubleConfirmButton");
        assert_eq!(lines(20001, conflict.clone()), "");
        let mut guarded = State {
            pending: Some(BTreeSet::new()),
            ..State::default()
        };
        log(&mut guarded, 20001, conflict);
        assert!(guarded.halted && guarded.failure.unwrap().contains("staffing conflict"));
    }

    #[test]
    fn only_positive_verified_limit_allows_missing_proxy_after_settlement() {
        let limit = |count: Value, max: Value| {
            let mut state = State {
                at_limit: Some(false),
                ..State::default()
            };
            let mut start = step("Fight", "StartButton1");
            start["details"]["exec_times"] = count;
            start["details"]["max_times"] = max;
            log(&mut state, 20002, start);
            log(&mut state, 20001, step("Fight", "CloudRepeatStop"));
            state
        };
        for (count, max) in [
            (json!(1), json!(2)),
            (json!(0), json!(0)),
            (json!(true), json!(1)),
            (json!(1), json!("1")),
        ] {
            assert!(
                limit(count, max)
                    .failure
                    .unwrap()
                    .contains("Auto-Deploy indicator was not confirmed")
            );
        }
        let mut state = limit(json!(1), json!(1));
        assert!(state.failure.is_none());
        log(&mut state, 20001, step("Fight", "PrtsErrorConfirm"));
        assert!(state.failure.unwrap().contains("Auto-Deploy error"));
    }
}
