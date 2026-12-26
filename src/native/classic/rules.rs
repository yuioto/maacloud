//! Small, version-gated overlays. Never edit the installed task definitions.
use super::vision::template;
use anyhow::Result;
use image::imageops::FilterType;
use serde_json::{Value, json};
use std::{env, fs, path::Path};
use tempfile::TempDir;

pub(super) fn enabled(cfg: &Value, version: &str) -> bool {
    matches!(cfg["maa_backend"].as_str(), Some("rrwl" | "x11"))
        && cfg
            .get("maa_pc_guard")
            .map_or(version == "v6.17.5", |v| v == true)
}

fn fight() -> Value {
    // Do not reach StartButton1 without first recognizing a checked proxy.
    // After settlement a missing mark must stop the loop, never toggle it.
    let stop = json!({"action":"DoNothing","postDelay":1500,"next":["Stop"],"onErrorNext":[]});
    json!({
        "FightBegin":{"next":[
            "Fight@UsePrts-AnnihilationSuccess", "Fight@UsePrts-Annihilation",
            "Fight@CloudChecked", "Fight@CloudEnable", "Fight@PRTS#next"
        ]},
        "PreStartCheck":{"next":[
            "SR-TarotClose", "UsePrts-AnnihilationSuccess", "CloudChecked", "CloudRepeatStop"
        ]},
        "SR-TarotClose":{"next":["PreStartCheck"]},
        "CloudRepeatStop":{"algorithm":"JustReturn","action":"Stop"},
        "FightMissionFailed":stop, "PrtsErrorConfirm":stop,
        "CloudChecked":{
            "template":"UsePrtsSuccess.png", "roi":[985,523,159,165], "next":["StartButton1"]
        },
        "CloudEnable":{
            "algorithm":"OcrDetect", "text":["代理指挥"], "roi":[1098,558,171,63],
            "action":"ClickSelf", "postDelay":500, "next":["CloudChecked"]
        },
        "AnnihilationConfirm":{
            "algorithm":"OcrDetect", "text":["常态事务代理卡"], "action":"DoNothing",
            "roi":[914,391,332,92], "sub":["CloudConfirm"]
        },
        "CloudConfirm":{
            "algorithm":"OcrDetect", "text":["确认使用"], "action":"ClickSelf",
            "roi":[1030,611,228,92]
        }
    })
}

fn production(rules: &mut Value) {
    // The filter persists across rooms. Verify the "unassigned" label before
    // returning from the roster, and never approve a reassignment conflict.
    let label = |text: &str, roi: [u32; 4], next: &str, click: bool| {
        json!({
            "algorithm":"OcrDetect", "text":[text], "roi":roi,
            "action":if click { "ClickSelf" } else { "DoNothing" },
            "postDelay":if click {600} else {0}, "next":[next]
        })
    };
    let top = [1054, 16, 132, 50];
    let mfg = "InfrastAddOperatorMfgAggressive";
    let trade = "InfrastAddOperatorTradeAggressive";
    rules["InfrastDormDoubleConfirmButton"] = json!({
        "action":"DoNothing", "next":[], "postDelay":1500
    });
    rules["InfrastBottomLeftTab"] = json!({"next":[mfg,trade,"Stop"]});
    for entry in [mfg, trade] {
        rules[entry] = json!({"action":"ClickSelf","next":["CloudIdle","CloudFilter"]});
    }
    rules["CloudIdle"] = label("未进驻", top, "CloudLeaveList", false);
    rules["CloudFilter"] = label("进驻状态", top, "CloudPickIdle", true);
    rules["CloudPickIdle"] = label("未进驻", [1054, 161, 132, 64], "CloudIdle", true);
    rules["CloudLeaveList"] = json!({
        "baseTask":"ReturnButton", "template":["Return.png","Return-White.png"],
        "next":["Stop"], "onErrorNext":[], "postDelay":1200
    });
}

pub(super) fn build(tasks: &[Value]) -> Value {
    let includes = |name: &str| tasks.iter().any(|t| t["type"] == name);
    let mut rules = if includes("Fight") {
        fight()
    } else {
        json!({})
    };
    if includes("Award") {
        rules["DailyTask"] = json!({
            "algorithm":"OcrDetect","text":["日常任务"],"roi":[466,10,213,60],
            "rectMove":[0,0,0,0],"action":"ClickSelf","postDelay":900,
            "next":["ReceiveAward","WeeklyTask"]
        });
        rules["WeeklyTask"] = json!({
            "algorithm":"OcrDetect","text":["周常任务"],"roi":[650,10,260,60],
            "action":"ClickSelf","postDelay":900,"next":["ReceiveAward","Stop"]
        });
        rules["CloseTaskAwardDouble"] = json!({"next":["AwardFinished","WeeklyTask"]});
    }
    if includes("Infrast") {
        rules["InfrastDefault"] = json!({"roi":[880,520,300,200]});
        rules["Infrast-Entry"] = json!({"onErrorNext":[]});
        // A single overlay covers the entire queue. Respect custom plans.
        if tasks
            .iter()
            .filter(|t| t["type"] == "Infrast")
            .all(|t| t["params"]["mode"] == 0)
        {
            production(&mut rules);
        }
    }
    rules
}

fn variants(root: &Path, overlay: &Path, rules: &mut Value) -> Result<()> {
    // Preserve both the original threshold and any click/next settings above.
    let src = root.join("resource/template/InfrastPic");
    let dest = overlay.join("resource/template");
    let mut add = |key: &str,
                   folder: &str,
                   file: &str,
                   target: &str,
                   expected,
                   (w, h),
                   threshold: f64|
     -> Result<bool> {
        let Some(image) = template(&src.join(folder).join(file), expected)? else {
            return Ok(false);
        };
        fs::create_dir_all(&dest)?;
        image
            .resize_exact(w, h, FilterType::Triangle)
            .save(dest.join(target))?;
        rules[key]["template"] = json!([file, target]);
        rules[key]["templThreshold"] = json!([threshold, 0.9]);
        Ok(true)
    };
    let filter = "InfrastOperListTabWorkStatusUnClicked";
    let has_filter = add(
        filter,
        "Filter",
        &format!("{filter}.png"),
        "PcWorkStatus.png",
        (58, 19),
        (54, 18),
        0.7,
    )?;
    for (room, expected, size) in [
        ("Mfg", (312, 41), (296, 39)),
        ("Trade", (311, 43), (292, 40)),
    ] {
        let name = format!("AddOperator{room}Aggressive");
        add(
            &format!("Infrast{name}"),
            "AddOperator",
            &format!("{name}.png"),
            &format!("Pc{name}.png"),
            expected,
            size,
            0.8,
        )?;
    }
    add(
        "InfrastFlagCombatRecord",
        "Product",
        "InfrastMfgDogFoodFlag.png",
        "PcCombatRecord.png",
        (106, 41),
        (103, 40),
        0.8,
    )?;
    if has_filter {
        rules[filter]["roi"] = json!([548, 20, 226, 44]);
    }
    Ok(())
}

pub(super) fn overlay(root: &Path, mut rules: Value) -> Result<TempDir> {
    let temp = match env::var_os("MAACLOUD_PC_TMP") {
        Some(path) => tempfile::tempdir_in(path)?,
        None => tempfile::tempdir()?,
    };
    let resource = temp.path().join("resource");
    fs::create_dir(&resource)?;
    if rules.get("InfrastDefault").is_some() {
        variants(root, temp.path(), &mut rules)?;
    }
    fs::write(resource.join("tasks.json"), serde_json::to_vec(&rules)?)?;
    Ok(temp)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::RgbImage;

    #[test]
    fn desktop_rules_are_scoped_to_the_local_backend_and_core_version() {
        let mut cfg = json!({"maa_backend":"x11"});
        assert!(enabled(&cfg, "v6.17.5"));
        assert!(!enabled(&cfg, "other"));
        cfg["maa_pc_guard"] = false.into();
        assert!(!enabled(&cfg, "v6.17.5"));
        cfg["maa_pc_guard"] = true.into();
        assert!(enabled(&cfg, "other"));
        cfg["maa_backend"] = "adb".into();
        assert!(!enabled(&cfg, "v6.17.5"));
        assert_eq!(build(&[]), json!({}));
        let rules = build(&[json!({"type":"Award"})]);
        assert!(rules.get("FightBegin").is_none());
        assert_eq!(rules["DailyTask"]["text"], json!(["日常任务"]));
        assert_eq!(rules["WeeklyTask"]["text"], json!(["周常任务"]));
        assert_eq!(rules["WeeklyTask"]["next"], json!(["ReceiveAward", "Stop"]));
        assert_eq!(
            rules["CloseTaskAwardDouble"]["next"],
            json!(["AwardFinished", "WeeklyTask"])
        );
    }

    #[test]
    fn fight_requires_positive_proxy_and_entrustment_markers() {
        let rules = build(&[json!({"type":"Fight"})]);
        let begin = rules["FightBegin"]["next"].as_array().unwrap();
        assert!(!begin.iter().any(|n| n == "Fight@StartButton1"));
        assert_eq!(&begin[2..4], &["Fight@CloudChecked", "Fight@CloudEnable"]);
        assert_eq!(rules["CloudEnable"]["next"], json!(["CloudChecked"]));
        assert_eq!(rules["CloudChecked"]["next"], json!(["StartButton1"]));
        assert_eq!(rules["CloudChecked"]["template"], "UsePrtsSuccess.png");
        assert_eq!(
            rules["PreStartCheck"]["next"],
            json!([
                "SR-TarotClose",
                "UsePrts-AnnihilationSuccess",
                "CloudChecked",
                "CloudRepeatStop"
            ])
        );
        assert_eq!(rules["CloudRepeatStop"]["action"], "Stop");
        for error in ["PrtsErrorConfirm", "FightMissionFailed"] {
            assert_eq!(rules[error]["action"], "DoNothing");
            assert_eq!(rules[error]["next"], json!(["Stop"]));
        }
        assert_eq!(
            rules["AnnihilationConfirm"]["text"],
            json!(["常态事务代理卡"])
        );
        assert_eq!(rules["AnnihilationConfirm"]["sub"], json!(["CloudConfirm"]));
        assert_eq!(rules["CloudConfirm"]["text"], json!(["确认使用"]));
    }

    #[test]
    fn automatic_shifts_filter_idle_staff_and_block_conflict_confirmation() {
        let automatic = json!({"type":"Infrast","params":{"mode":0}});
        let base = build(std::slice::from_ref(&automatic));
        assert_eq!(
            base["InfrastDormDoubleConfirmButton"]["action"],
            "DoNothing"
        );
        assert_eq!(base["InfrastDormDoubleConfirmButton"]["next"], json!([]));
        assert_eq!(base["CloudIdle"]["text"], json!(["未进驻"]));
        assert_eq!(base["CloudIdle"]["action"], "DoNothing");
        assert_eq!(base["CloudIdle"]["next"], json!(["CloudLeaveList"]));
        assert_eq!(base["CloudLeaveList"]["next"], json!(["Stop"]));
        assert_eq!(base["CloudPickIdle"]["next"], json!(["CloudIdle"]));
        let mixed = build(&[automatic, json!({"type":"Infrast","params":{"mode":10000}})]);
        assert!(mixed.get("InfrastDormDoubleConfirmButton").is_none());
        assert!(mixed.get("InfrastBottomLeftTab").is_none());
        assert_eq!(mixed["Infrast-Entry"]["onErrorNext"], json!([]));
        assert_eq!(mixed["InfrastDefault"]["roi"], json!([880, 520, 300, 200]));
    }

    #[test]
    fn overlay_skips_unknown_images_and_preserves_original_templates_and_actions() -> Result<()> {
        let install = tempfile::tempdir()?;
        let src = install.path().join("resource/template/InfrastPic");
        fs::create_dir_all(src.join("Filter"))?;
        let tab = "InfrastOperListTabWorkStatusUnClicked";
        let original = src.join("Filter").join(format!("{tab}.png"));
        RgbImage::new(64, 22).save(&original)?;
        let rules = build(&[json!({"type":"Infrast","params":{"mode":0}})]);
        let read = |dir: &TempDir| -> Result<Value> {
            Ok(serde_json::from_slice(&fs::read(
                dir.path().join("resource/tasks.json"),
            )?)?)
        };
        assert!(
            read(&overlay(install.path(), rules.clone())?)?
                .get(tab)
                .is_none()
        );
        RgbImage::new(58, 19).save(&original)?;
        let saved = fs::read(&original)?;
        fs::create_dir_all(src.join("AddOperator"))?;
        for (room, w, h) in [("Trade", 311, 43), ("Mfg", 312, 41)] {
            RgbImage::new(w, h)
                .save(src.join(format!("AddOperator/AddOperator{room}Aggressive.png")))?;
        }
        let temp = overlay(install.path(), rules)?;
        let data = read(&temp)?;
        assert_eq!(saved, fs::read(original)?);
        assert_eq!(data[tab]["templThreshold"], json!([0.7, 0.9]));
        let dest = temp.path().join("resource/template");
        assert_eq!(
            image::image_dimensions(dest.join("PcWorkStatus.png"))?,
            (54, 18)
        );
        for (room, size) in [("Trade", (292, 40)), ("Mfg", (296, 39))] {
            let name = format!("AddOperator{room}Aggressive");
            let label = &data[format!("Infrast{name}")];
            assert_eq!(label["action"], "ClickSelf");
            assert_eq!(label["next"], json!(["CloudIdle", "CloudFilter"]));
            assert_eq!(label["templThreshold"], json!([0.8, 0.9]));
            assert_eq!(label["template"][0], format!("{name}.png"));
            assert_eq!(
                image::image_dimensions(dest.join(format!("Pc{name}.png")))?,
                size
            );
        }
        drop(temp);
        assert!(!dest.exists());
        Ok(())
    }
}
