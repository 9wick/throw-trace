use crate::cache::CachedRun;
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Graph {
    compiler: String,
    globals: BTreeMap<PathBuf, bool>,
    nodes: BTreeMap<PathBuf, Node>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Node {
    context: String,
    token: String,
    edges: Vec<PathBuf>,
    observations: BTreeMap<String, Vec<PathBuf>>,
}

#[derive(Serialize)]
struct Previous<'a> {
    graph: &'a Graph,
    inputs: &'a crate::inputs::Inputs,
    scopes: &'a BTreeMap<PathBuf, String>,
}

#[derive(Serialize)]
struct Request<'a> {
    files: &'a [PathBuf],
    server: &'a str,
    previous: Option<Previous<'a>>,
}

#[derive(Deserialize)]
pub struct Analysis {
    pub graph: Graph,
    pub scopes: BTreeMap<PathBuf, String>,
    pub inputs: Option<crate::inputs::Inputs>,
}

pub fn scopes(files: &[PathBuf], server: &str, saved: Option<&CachedRun>) -> Result<Analysis> {
    let mut child = Command::new("node")
        .args(["--input-type=module", "-e", include_str!("imports.mjs")])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let input = child.stdin.take().context("missing compiler input")?;
    let previous =
        saved.map(|run| Previous { graph: &run.graph, inputs: &run.inputs, scopes: &run.scopes });
    let written = write_request(input, &Request { files, server, previous });
    let output = child.wait_with_output()?;
    ensure!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    written?;
    Ok(serde_json::from_slice(&output.stdout)?)
}

fn write_request(input: impl Write, request: &Request<'_>) -> Result<()> {
    let mut writer = BufWriter::new(input);
    serde_json::to_writer(&mut writer, request)?;
    writer.flush()?;
    Ok(())
}
