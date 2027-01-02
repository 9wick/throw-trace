use anyhow::{ensure, Context, Result};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::{Command, Stdio};

#[derive(serde::Deserialize)]
pub struct Analysis {
    pub scopes: BTreeMap<PathBuf, String>,
    pub inputs: Option<crate::inputs::Inputs>,
}

pub fn scopes(files: &[PathBuf], server: &str) -> Result<Analysis> {
    let mut child = Command::new("node")
        .args(["--input-type=module", "-e", include_str!("imports.mjs")])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let input = child.stdin.take().context("missing compiler input")?;
    let written =
        serde_json::to_writer(input, &serde_json::json!({ "files": files, "server": server }));
    let output = child.wait_with_output()?;
    ensure!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    written?;
    Ok(serde_json::from_slice(&output.stdout)?)
}
