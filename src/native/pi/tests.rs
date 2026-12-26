use super::*;
use std::{fs, path::Path};
use tempfile::tempdir;

fn config(dir: &Path) -> Value {
    json!({"project":dir, "controller":"Desktop"})
}

fn fixture() -> Result<Project> {
    Project::load(&config(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixture"),
    ))
}

fn job(options: Value) -> Value {
    json!({"tasks":[{"name":"Click","option":options}]})
}

#[test]
fn validate_and_interpolate_inputs() -> Result<()> {
    let p = fixture()?;
    let plan = p.plan(&job(json!({"Location":{"X":"42"}})))?;
    assert_eq!(plan[0].0, "Inspect");
    assert_eq!(
        plan[0].1["Inspect"]["action"]["param"]["target"],
        json!([42, 15, 1, 1])
    );
    for bad in [json!("1x"), json!("not a number"), json!({"x":"22"})] {
        assert!(p.plan(&job(json!({"Location":{"X":bad}}))).is_err());
    }
    Ok(())
}

#[test]
fn checkbox_limits_and_declaration_order() -> Result<()> {
    let mut p = fixture()?;
    for case in p.manifest["option"]["Flags"]["cases"]
        .as_array_mut()
        .unwrap()
    {
        case["pipeline_override"] = json!({"Node":{"value":case["name"]}});
    }
    let choose = |values: Value| p.plan(&job(json!({"Flags":values})));
    assert_eq!(choose(json!(["A", "B"]))?, choose(json!(["B", "A"]))?);
    assert_eq!(choose(json!(["B", "A"]))?[0].1["Node"]["value"], "B");
    for bad in [
        json!([]),
        json!(["A", "A"]),
        json!(["A", "B", "C"]),
        json!(["?"]),
        json!("A"),
    ] {
        assert!(choose(bad).is_err());
    }
    Ok(())
}

fn project_json() -> Value {
    json!({"interface_version":2, "controller":[{"name":"Desktop","type":"Adb"}],
        "name":"Demo", "resource":[{"name":"Test"}]})
}

#[test]
fn jsonc_imports_nested_options_and_localized_labels() -> Result<()> {
    let d = tempdir()?;
    let cfg = config(d.path());
    fs::write(
        d.path().join("interface.json"),
        concat!(
            "\u{feff}",
            r#"{
        "interface_version":2, // comment
        "name":"Demo","controller":[{"name":"Desktop","type":"Adb"}],
        "resource":[{"name":"R"}], "import":["part.json","shared.json",],
        "languages":{"zh_cn":"zh.json"}, /* keep trailing commas */ }"#
        ),
    )?;
    fs::write(d.path().join("zh.json"), r#"{"title":"任务一"}"#)?;
    fs::write(d.path().join("shared.json"), json!({
        "task":[{"name":"Click","entry":"Entry","label":"$title","option":["Enabled"]}],
        "option":{"Enabled":{"type":"switch","cases":[{"name":"On","option":["Items"]},{"name":"Off"}]}}
    }).to_string())?;
    fs::write(
        d.path().join("part.json"),
        json!({
            "import":["shared.json"],
            "option":{"Items":{"type":"checkbox","cases":[
                {"name":"A","pipeline_override":{"Entry":{"a":1}}},
                {"name":"B","pipeline_override":{"Entry":{"b":"http://host"}}}
            ]}}
        })
        .to_string(),
    )?;
    let p = Project::load(&cfg)?;
    let catalog = catalog(&cfg, None)?;
    assert_eq!(catalog["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(catalog["tasks"][0]["label"], "任务一");
    assert_eq!(catalog["adb"], true);
    let plan = p.plan(&job(json!({"Items":["A","B"]})))?;
    assert_eq!(plan[0].1, json!({"Entry":{"a":1,"b":"http://host"}}));
    assert!(
        p.plan(&job(json!({"Enabled":"Off","Items":["A"]})))
            .is_err()
    );
    Ok(())
}

#[test]
fn confine_imports_and_labels_and_bound_depth() -> Result<()> {
    let dir = tempdir()?;
    let project = dir.path().join("project");
    fs::create_dir(&project)?;
    let cfg = config(&project);
    let path = project.join("interface.json");
    let foreign = dir.path().join("other.json");
    fs::write(&foreign, "{}")?;
    let mut pi = project_json();
    fs::write(
        project.join("loop.json"),
        r#"{"import":["interface.json"]}"#,
    )?;
    fs::write(project.join("deep.json"), "[".repeat(1000))?;
    for file in [
        "../other.json",
        foreign.to_str().unwrap(),
        "loop.json",
        "deep.json",
    ] {
        pi["import"] = json!([file]);
        fs::write(&path, pi.to_string())?;
        assert!(Project::load(&cfg).is_err());
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&foreign, project.join("link.json"))?;
        pi["import"] = json!(["link.json"]);
        fs::write(&path, pi.to_string())?;
        assert!(Project::load(&cfg).is_err());
    }
    pi["import"] = json!([]);
    pi["languages"] = json!({"zh_cn":"../other.json"});
    fs::write(&path, pi.to_string())?;
    assert!(catalog(&cfg, None).is_err());
    Ok(())
}

#[test]
fn options_reject_cycles_and_invalid_types() -> Result<()> {
    let mut p = fixture()?;
    for invalid in [json!(true), json!(-1), json!(4), json!("1")] {
        p.manifest["option"]["Flags"]["min_count"] = invalid;
        assert!(p.plan(&job(json!({}))).is_err());
    }
    p.manifest["option"]["Flags"]["min_count"] = json!(0);
    p.manifest["option"]["Flags"]["option"] = json!(["Check"]);
    p.manifest["option"]["Check"]["option"] = json!(["Flags"]);
    assert!(p.plan(&job(json!({}))).is_err());
    p.manifest["option"]["Check"]["option"] = json!([]);
    p.manifest["option"]["Check"]["type"] = json!("script");
    assert!(p.plan(&job(json!({}))).is_err());
    Ok(())
}

#[test]
fn order_global_resource_controller_task_and_local_overrides() -> Result<()> {
    let mut p = fixture()?;
    p.manifest["global_option"] = json!(["G"]);
    p.resource["option"] = json!(["R"]);
    p.controller["option"] = json!(["C"]);
    for (name, value) in [
        ("G", json!({"g":1,"r":1})),
        ("R", json!({"r":2,"c":2})),
        ("C", json!({"c":3,"t":3})),
    ] {
        p.manifest["option"][name] =
            json!({"cases":[{"name":"Yes","pipeline_override":{"Node":value}}]});
    }
    p.manifest["task"][0]["pipeline_override"] = json!({"Node":{"t":4,"x":0}});
    p.manifest["option"]["Location"]["pipeline_override"] =
        json!({"Node":{"x":"{X}","text":"x={X}"}});
    let mut req = job(json!({"Location":{"X":"42"}}));
    req["global"] = json!({"Location":{"X":"111"}});
    assert_eq!(
        p.plan(&req)?[0].1["Node"],
        json!({"g":1,"r":2,"c":3,"t":4,"x":42,"text":"x=42"})
    );
    Ok(())
}

#[test]
fn presets_filter_incompatible_and_disabled_tasks() -> Result<()> {
    let mut p = fixture()?;
    p.manifest["task"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name":"Other","entry":"Other","controller":["Windows"]}));
    p.manifest["preset"] = json!([
        {"name":"Daily","task":[{"name":"Click","enabled":false},{"name":"Other"},{"name":"Click"}]},
        {"name":"Empty","task":[{"name":"Other"}]},
        {"name":"Hidden","resource":["No"],"task":[{"name":"Click"}]}
    ]);
    assert_eq!(p.plan(&json!({"preset":"Daily"}))?.len(), 1);
    assert!(p.plan(&json!({"preset":"Empty"})).is_err());
    assert!(p.plan(&json!({"preset":"Hidden"})).is_err());
    assert!(p.plan(&json!({"tasks":[{"name":"Other"}]})).is_err());
    let out = p.describe(&json!({}), false)?;
    assert_eq!(out["presets"].as_array().unwrap().len(), 1);
    assert_eq!(out["tasks"].as_array().unwrap().len(), 1);
    Ok(())
}

fn shortcut(project: &mut Project, tokens: Value, binding: &str) -> Result<Value> {
    project.manifest["option"]["Location"] = json!({
        "type":"hotkey","hotkeys":[{"name":"K","default":binding}],
        "pipeline_override":{"Node":{"key":tokens}}
    });
    Ok(project.plan(&job(json!({})))?[0].1["Node"]["key"].clone())
}

#[test]
fn modifier_syntax_aliases_and_missing_keys() -> Result<()> {
    let mut p = fixture()?;
    let tokens = json!(["{K}.modifier1", "{K}.modifier2", "{K}.primary", "{K}"]);
    for (kind, codes) in [
        ("Adb", [113, 57, 33, 33]),
        ("Win32", [17, 18, 69, 69]),
        ("WlRoots", [29, 56, 18, 18]),
    ] {
        p.controller["type"] = json!(kind);
        assert_eq!(
            shortcut(&mut p, tokens.clone(), "Ctrl+Alt+E")?,
            json!(codes)
        );
    }
    let aliases = json!([
        "{K.modifier1}",
        "{K}.modifiers[1]",
        "{K.primary}",
        "{K.modifiers[0]}"
    ]);
    assert_eq!(
        shortcut(&mut p, aliases, "Ctrl+Alt+E")?,
        json!([29, 56, 18, 29])
    );
    for missing in ["{K}.modifier2", "{K.modifier2}"] {
        assert!(
            shortcut(&mut p, json!(missing), "Ctrl+E")
                .unwrap_err()
                .to_string()
                .contains("missing hotkey")
        );
    }
    assert!(shortcut(&mut p, json!("{K}"), "Ctrl+F13").is_err());
    Ok(())
}

#[test]
fn pipeline_and_generated_keys_are_mapped_once() -> Result<()> {
    let mut p = fixture()?;
    for kind in ["WlRoots", "Linux", "Win32"] {
        p.controller["type"] = json!(kind);
        let settings = kind.to_lowercase();
        p.controller[&settings] = json!({"use_win32_vk_code":true});
        assert_eq!(shortcut(&mut p, json!("{K.primary}"), "R")?, 82);
        assert_eq!(shortcut(&mut p, json!("{K}"), "F4")?, 115);
        for (vk, evdev) in [(164, 56), (27, 1), (82, 19), (69, 18), (115, 62), (123, 88)] {
            assert_eq!(p.map_key(vk), Some(evdev));
        }
        assert_eq!(p.map_key(255), None);
        if kind != "Win32" {
            p.controller[&settings]["use_win32_vk_code"] = false.into();
            assert_eq!(shortcut(&mut p, json!("{K.primary}"), "R")?, 19);
            assert_eq!(p.map_key(27), Some(27));
        }
    }
    Ok(())
}

#[test]
fn pretasks_allow_only_local_programs_and_validated_arguments() -> Result<()> {
    let mut p = fixture()?;
    p.manifest["pretask"] = json!([{"name":"Boot","exec":"local/app","args":["--config"],"option":["Location","Flags"]}]);
    let allowed = json!({"allow_pretasks":["Boot"]});
    let mut req = job(json!({}));
    req["pretask"] = json!({"Boot":{"Location":{"X":"34"},"Flags":["B","A"]}});
    assert!(p.pretasks(&json!({}), &req).is_err());
    let result = p.pretasks(&allowed, &req)?;
    assert_eq!(result[0].0, "local/app");
    assert_eq!(result[0].1.len(), 2);
    assert_eq!(result[0].1[0], "--config");
    assert_eq!(
        serde_json::from_str::<Value>(&result[0].1[1])?,
        json!({"Location":{"X":"34"},"Flags":["A","B"]})
    );
    for invalid in [
        json!({"Unknown":{}}),
        json!({"Boot":{"exec":"other"}}),
        json!({"Boot":{"Location":{"extra":"test"}}}),
        json!({"Boot":{"Location":{"X":"wrong"}}}),
        json!({"Boot":{"Flags":["A","A"]}}),
    ] {
        req["pretask"] = invalid;
        assert!(p.pretasks(&allowed, &req).is_err());
    }
    p.manifest["preset"] = json!([{"name":"Daily","task":[{"name":"Click"}],
        "pretask":[{"name":"Boot","option":{"Flags":["B"]}},{"name":"Skip","enabled":false}]}]);
    let result = p.pretasks(&allowed, &json!({"preset":"Daily"}))?;
    assert_eq!(
        serde_json::from_str::<Value>(&result[0].1[1])?,
        json!({"Location":{"X":"15"},"Flags":["B"]})
    );
    Ok(())
}

#[test]
fn password_fields_are_locked_before_storage_and_errors_are_redacted() -> Result<()> {
    let d = tempdir()?;
    let cfg = config(d.path());
    let mut pi = project_json();
    pi["task"] = json!([{"name":"Click","entry":"Click"},{"name":"Login","entry":"Login","option":["Secret"]}]);
    pi["option"] = json!({"Secret":{"type":"input","inputs":[{"name":"pwd","password":true,"default":"HIDDEN"}]}});
    pi["pretask"] = json!({"name":"Boot","exec":"local/app","option":["Secret"]});
    fs::write(d.path().join("interface.json"), pi.to_string())?;
    let out = catalog(&cfg, None)?;
    assert_eq!(out["options"]["Secret"]["locked"], true);
    assert!(!out.to_string().contains("HIDDEN"));
    let submitted = json!({"Secret":{"pwd":"HIDDEN"}});
    for req in [
        job(submitted.clone()),
        json!({"tasks":[{"name":"Login"}]}),
        json!({"tasks":[{"name":"Click"}],"global":submitted}),
        json!({"tasks":[{"name":"Click"}],"pretask":{"Boot":submitted}}),
        json!({"tasks":[{"name":"Login","enabled":false,"option":submitted},{"name":"Click"}]}),
    ] {
        let error = catalog(&cfg, Some(&req)).unwrap_err().to_string();
        assert!(error.contains("password") && !error.contains("HIDDEN"));
    }
    let p = Project::load(&cfg)?;
    assert!(
        p.pretasks(
            &json!({"allow_pretasks":["Boot"]}),
            &json!({"pretask":{"Boot":{}}})
        )
        .is_err()
    );
    assert_eq!(catalog(&cfg, Some(&job(json!({}))))?, json!({"adb":true}));
    let error = p.plan(&json!({"tasks":[{"name":"HIDDEN"}]})).unwrap_err();
    assert!(!format!("{error:#}").contains("HIDDEN"));
    Ok(())
}

#[test]
fn typed_placeholders_and_strict_validation() -> Result<()> {
    let mut p = fixture()?;
    p.manifest["option"]["Location"] = json!({
        "type":"input",
        "inputs":[
            {"name":"N","pipeline_type":"float","default":"2.5"},
            {"name":"Flag","pipeline_type":"bool","default":"True"},
            {"name":"Value","verify":"","default":"{N}"}
        ],
        "pipeline_override":{"Node":{"values":["{N}","{Flag}","{Value}","enabled={Flag}"]}}
    });
    assert_eq!(
        p.plan(&job(json!({})))?[0].1["Node"]["values"],
        json!([2.5, true, "{N}", "enabled=True"])
    );
    for fields in [
        json!({"N":"NaN"}),
        json!({"Flag":"[]"}),
        json!({"Flag":"1"}),
        json!({"Value":["x"]}),
    ] {
        assert!(p.plan(&job(json!({"Location":fields}))).is_err());
    }
    p.manifest["option"]["Location"]["inputs"][2]["verify"] = json!("(");
    assert!(p.plan(&job(json!({}))).is_err());
    Ok(())
}

#[test]
fn direct_checks_use_controller_kind_instead_of_name() -> Result<()> {
    let d = tempdir()?;
    let cfg = config(d.path());
    let mut pi = project_json();
    pi["task"] = json!([{"name":"Click","entry":"Click"}]);
    fs::write(d.path().join("interface.json"), pi.to_string())?;
    let check = |backend: &str| {
        let mut local = cfg.clone();
        local["backend"] = json!(backend);
        catalog(&local, Some(&job(json!({}))))
    };
    assert_eq!(check("adb")?["adb"], true);
    assert_eq!(check("rrwl")?["adb"], false);
    assert!(check("x11").is_err());
    pi["controller"][0]["type"] = json!("Win32");
    fs::write(d.path().join("interface.json"), pi.to_string())?;
    assert_eq!(check("x11")?["adb"], false);
    Ok(())
}
