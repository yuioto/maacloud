//! Exercise the public forms rather than generating test jobs behind the UI.
use crate::{chrome::Chrome, service::until};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{fs, path::Path};

fn parameters(page: &mut Chrome) -> Result<Value> {
    page.eval("JSON.parse($('params').value)")
}

fn steps(page: &mut Chrome) -> Result<Value> {
    page.eval("JSON.parse($('params').value).tasks.map(t=>t.type)")
}

fn plan_action(page: &mut Chrome, label: &str) -> Result<()> {
    let button = format!(
        "[...document.querySelectorAll('#plans button')].find(b=>b.textContent==={})",
        json!(label)
    );
    page.click_element(&button, false)
}

fn daily(page: &mut Chrome) -> Result<()> {
    page.select("#engine", "maa")?;
    assert_eq!(
        page.eval("document.querySelectorAll('#choices option').length")?,
        6
    );
    page.select("#choices > select", "")?;
    assert_eq!(
        page.eval("document.querySelector('#choices select').selectedOptions[0].textContent")?,
        "CN daily routine"
    );
    assert_eq!(steps(page)?, json!(["StartUp", "Mall", "Award"]));
    let defaults = &parameters(page)?["tasks"];
    assert_eq!(defaults[1]["params"]["shopping"], false);
    assert_eq!(defaults[1]["params"]["credit_fight"], false);
    assert_eq!(defaults[2]["params"]["recruit"], false);
    for label in [
        "Auto-deploy 1-7 once",
        "Run Annihilation once",
        "Rotate base staff",
    ] {
        page.click_element(&format!("[...document.querySelectorAll('#choices label')].find(e=>e.textContent.startsWith({}))?.querySelector('input')",json!(label)),false)?;
    }
    assert_eq!(
        steps(page)?,
        json!(["StartUp", "Fight", "Fight", "Mall", "Infrast", "Award"])
    );
    let tasks = &parameters(page)?["tasks"];
    for (index, stage) in [(1, "1-7"), (2, "Annihilation")] {
        let p = &tasks[index]["params"];
        assert_eq!(p["stage"], stage);
        assert_eq!(p["times"], 1);
        assert_eq!(p["series"], 1);
        for key in ["medicine", "stone", "medicine_expire_days"] {
            assert_eq!(p[key], 0, "unexpected {key}");
        }
    }
    assert_eq!(tasks[4]["params"]["mode"], 0);
    assert_eq!(tasks[4]["params"]["drones"], "_NotUse");
    println!("Classic daily defaults and opt-in battles passed");
    Ok(())
}

pub(super) fn classic(page: &mut Chrome) -> Result<()> {
    daily(page)?;
    page.select("#choices > select", "Fight")?;
    page.select("#choices input:not([type=number])", "CE-5")?;
    page.select("#choices input[type=number]", "2")?;
    let fight = parameters(page)?["tasks"][0].take();
    assert_eq!(
        fight["params"],
        json!({
            "stage":"CE-5","times":2,"medicine":0,"stone":0,"medicine_expire_days":0,"series":1
        })
    );
    page.select("#timeout", "120")?;
    page.select("#recipeName", "日常测试")?;
    page.click("#saveRecipe")?;
    page.wait("!$('recipeList').hidden && $('recipes').options.length===1")?;
    page.select("#choices > select", "Award")?;
    page.click("#appendRecipe")?;
    page.wait("JSON.parse($('params').value).tasks.length===2")?;
    assert_eq!(steps(page)?, json!(["Award", "Fight"]));
    page.select("#timeout", "60")?;
    page.click("#loadRecipe")?;
    page.wait("$('timeout').value==='120'")?;
    assert_eq!(parameters(page)?, json!({"tasks":[fight]}));
    ensure!(page.eval("!document.querySelector('#runs .row')")? == true);
    page.click("#timing summary")?;
    page.click("#daily")?;
    let first = page.eval(
        "(()=>{const t=new Date(Date.now()+1800000);
        return new Date(t.getTime()-t.getTimezoneOffset()*60000).toISOString().slice(0,16)})()",
    )?;
    page.select("#first", first.as_str().unwrap())?;
    page.click("#schedule")?;
    page.wait(
        "$('plans').innerText.includes('maa · Fight') && $('plans').innerText.includes('30 left')",
    )?;
    page.confirm_next();
    page.click("#deleteRecipe")?;
    page.wait("$('recipeList').hidden")?;
    ensure!(page.eval("$('plans').innerText.includes('maa · Fight')")? == true);
    plan_action(page, "Pause")?;
    plan_action(page, "Resume")?;
    page.wait("$('plans').innerText.includes('Pause')")?;
    page.confirm_next();
    plan_action(page, "Skip once")?;
    page.wait("$('plans').innerText.includes('29 left')")?;
    plan_action(page, "Remove")?;
    page.wait("$('plansBox').hidden")?;
    println!("Save, append, load, schedule, pause, resume, skip and delete passed");
    Ok(())
}

pub(super) fn project(page: &mut Chrome, commands: &Path) -> Result<()> {
    page.select("#engine", "maafw")?;
    page.select("#choices input:not([type=checkbox])", "42")?;
    let a = "#choices fieldset label:nth-of-type(1) input";
    let b = "#choices fieldset label:nth-of-type(2) input";
    page.click(a)?;
    ensure!(
        page.eval("!document.querySelector('#choices fieldset input').validity.valid")? == true
    );
    page.click(b)?;
    page.click(a)?;
    ensure!(page.eval("document.querySelectorAll('#choices fieldset input')[2].disabled")? == true);
    page.click("#choices [role=switch]")?;
    let opts = &parameters(page)?["tasks"][0]["option"];
    assert_eq!(opts["Check"], "Yes");
    assert_eq!(opts["Flags"], json!(["B", "A"]));
    page.click("#start")?;
    page.wait("$('runs').innerText.includes('Completed')")?;
    ensure!(fs::read_to_string(commands)?.contains("shell input tap 42 15"));
    // Finish between the last refresh and a takeover click. No stale dialog
    // should appear after rechecking the signed run state.
    page.eval("current={id:'already-finished'}; $('control').click()")?;
    page.wait("screenVideo.videoWidth===1280 && channel?.readyState==='open'")?;
    page.click("#video")?;
    let taps = until(5, || {
        let n = fs::read_to_string(commands)?
            .matches("shell input tap")
            .count();
        Ok((n >= 2).then_some(n))
    })?;
    assert_eq!(taps, 2);
    page.click("#disconnect")?;
    page.wait("!$('view').disabled")?;
    println!("PI task options, signed ADB click and manual control passed");
    Ok(())
}
