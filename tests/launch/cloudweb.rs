//! A real browser on a private seat, with no network page or existing profile.
use super::*;

pub(super) fn fixture(root: &Path) -> Result<(std::path::PathBuf, Value)> {
    let browser = env::var("CHROME").unwrap_or_else(|_| "/usr/bin/google-chrome-stable".into());
    let site = root.join("index.html");
    fs::write(
        &site,
        r#"<!doctype html><title>Ready</title>
<style>html {background:rgb(75,75,75)}</style>
<script>let n = 0; onclick = () => document.title = "Received-" + (++n);</script>"#,
    )?;
    let profile = json!({
        "program":browser, "env":{"PATH":"/usr/bin:/bin"},
        "args":["--ozone-platform=wayland","--disable-gpu","--no-first-run",
            "--no-default-browser-check","--disable-background-networking","--disable-sync",
            "--disable-extensions","--password-store=basic",
            format!("--user-data-dir={}",root.join("chrome").display()),
            format!("--app=file://{}",site.display())]
    });
    let project = root.join("fixture");
    fs::create_dir_all(project.join("resource/pipeline"))?;
    fs::write(
        project.join("interface.json"),
        json!({
            "interface_version":2,"name":"Local browser",
            "controller":[{"type":"Custom","name":"Desktop"}],
            "resource":[{"name":"Test","path":["resource"]}],
            "task":[{"name":"Click","entry":"PageReady"}]
        })
        .to_string(),
    )?;
    // Wait for the site itself. A mapped surface can still show browser startup.
    fs::write(
        project.join("resource/pipeline/check.json"),
        json!({"PageReady":{
            "recognition":"ColorMatch","lower":[74,74,74],"upper":[76,76,76],
            "roi":[620,340,40,40],"count":512,
            "action":"Click","target":[640,360,1,1]
        }})
        .to_string(),
    )?;
    Ok((project, profile))
}
