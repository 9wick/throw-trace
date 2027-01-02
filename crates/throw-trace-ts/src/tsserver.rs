//! Communication with TypeScript's tsserver for semantic type information.

use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use thiserror::Error;

#[derive(Error, Debug)]
pub enum TsServerError {
    #[error("Failed to spawn tsserver: {0}")]
    SpawnFailed(#[from] std::io::Error),
    #[error("tsserver not found. Install TypeScript: npm install -g typescript")]
    NotFound,
    #[error("Failed to parse response: {0}")]
    ParseError(#[from] serde_json::Error),
    #[error("tsserver returned error: {0}")]
    ServerError(String),
}

#[derive(Serialize)]
struct Request<'a> {
    seq: u32,
    #[serde(rename = "type")]
    msg_type: &'static str,
    command: &'a str,
    arguments: serde_json::Value,
}

#[derive(Deserialize, Debug)]
struct Response {
    #[serde(rename = "type")]
    msg_type: String,
    #[allow(dead_code)]
    command: Option<String>,
    request_seq: Option<u32>,
    success: Option<bool>,
    body: Option<serde_json::Value>,
    message: Option<String>,
}

#[derive(Deserialize, Debug, Clone)]
pub struct FileSpan {
    pub file: String,
    pub start: Position,
    pub end: Position,
}

#[derive(Deserialize, Debug, Clone)]
pub struct Position {
    pub line: u32,
    pub offset: u32,
}

pub struct TsServer {
    executable: String,
    connection: Option<Connection>,
    seq: AtomicU32,
}

struct Connection {
    process: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl TsServer {
    pub fn new() -> Result<Self, TsServerError> {
        Ok(Self { executable: which_tsserver()?, connection: None, seq: AtomicU32::new(0) })
    }

    fn connect(&mut self) -> Result<&mut Connection, TsServerError> {
        if let Some(ref mut connection) = self.connection {
            return Ok(connection);
        }
        let mut process = Command::new(&self.executable)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;

        let stdin = process.stdin.take().expect("stdin should be piped");
        let stdout = BufReader::new(process.stdout.take().expect("stdout should be piped"));

        Ok(self.connection.insert(Connection { process, stdin, stdout }))
    }

    fn next_seq(&self) -> u32 {
        self.seq.fetch_add(1, Ordering::SeqCst) + 1
    }

    fn send_request(
        &mut self,
        command: &str,
        arguments: serde_json::Value,
    ) -> Result<u32, TsServerError> {
        let seq = self.next_seq();
        let request = Request { seq, msg_type: "request", command, arguments };

        let json = serde_json::to_string(&request)?;
        let connection = self.connect()?;
        writeln!(connection.stdin, "{json}")?;
        connection.stdin.flush()?;

        Ok(seq)
    }

    fn read_response(&mut self, expected_seq: u32) -> Result<Response, TsServerError> {
        loop {
            let mut line = String::new();
            if self.connect()?.stdout.read_line(&mut line)? == 0 {
                return Err(TsServerError::ServerError("tsserver closed stdout".into()));
            }

            let line = line.trim();
            if line.is_empty() || line.starts_with("Content-Length:") {
                continue;
            }

            let response: Response = serde_json::from_str(line)?;

            if response.msg_type == "response" && response.request_seq == Some(expected_seq) {
                if response.success == Some(false) {
                    return Err(TsServerError::ServerError(
                        response.message.unwrap_or_else(|| "Unknown error".to_string()),
                    ));
                }
                return Ok(response);
            }
        }
    }

    pub fn open_file(&mut self, file_path: &Path) -> Result<(), TsServerError> {
        let abs_path = file_path.canonicalize().unwrap_or_else(|_| file_path.to_path_buf());
        let seq = self.send_request(
            "open",
            serde_json::json!({
                "file": abs_path.to_string_lossy()
            }),
        )?;
        self.read_response(seq)?;
        Ok(())
    }

    /// Get the type definition locations for a symbol at the given position.
    /// For union types, returns multiple locations (one per constituent type).
    pub fn type_definition(
        &mut self,
        file_path: &Path,
        line: u32,
        offset: u32,
    ) -> Result<Vec<FileSpan>, TsServerError> {
        let abs_path = file_path.canonicalize().unwrap_or_else(|_| file_path.to_path_buf());
        let seq = self.send_request(
            "typeDefinition",
            serde_json::json!({
                "file": abs_path.to_string_lossy(),
                "line": line,
                "offset": offset
            }),
        )?;

        let response = self.read_response(seq)?;

        if let Some(body) = response.body {
            let spans: Vec<FileSpan> = serde_json::from_value(body)?;
            Ok(spans)
        } else {
            Ok(Vec::new())
        }
    }

    /// Get the definition locations for a symbol at the given position.
    /// Returns the file and position where the symbol is defined.
    pub fn definition(
        &mut self,
        file_path: &Path,
        line: u32,
        offset: u32,
    ) -> Result<Vec<FileSpan>, TsServerError> {
        let abs_path = file_path.canonicalize().unwrap_or_else(|_| file_path.to_path_buf());
        let seq = self.send_request(
            "definition",
            serde_json::json!({
                "file": abs_path.to_string_lossy(),
                "line": line,
                "offset": offset
            }),
        )?;

        let response = self.read_response(seq)?;

        if let Some(body) = response.body {
            let spans: Vec<FileSpan> = serde_json::from_value(body)?;
            Ok(spans)
        } else {
            Ok(Vec::new())
        }
    }

    /// Get quick info (hover) for a symbol at the given position.
    pub fn quick_info(
        &mut self,
        file_path: &Path,
        line: u32,
        offset: u32,
    ) -> Result<Option<String>, TsServerError> {
        let abs_path = file_path.canonicalize().unwrap_or_else(|_| file_path.to_path_buf());
        let seq = self.send_request(
            "quickinfo",
            serde_json::json!({
                "file": abs_path.to_string_lossy(),
                "line": line,
                "offset": offset
            }),
        )?;

        let response = self.read_response(seq)?;

        if let Some(body) = response.body {
            if let Some(display) = body.get("displayString") {
                return Ok(display.as_str().map(String::from));
            }
        }
        Ok(None)
    }

    /// Update file content virtually (without writing to disk).
    pub fn update_open(
        &mut self,
        file_path: &Path,
        line: u32,
        offset: u32,
        new_text: &str,
    ) -> Result<(), TsServerError> {
        let abs_path = file_path.canonicalize().unwrap_or_else(|_| file_path.to_path_buf());
        let seq = self.send_request(
            "updateOpen",
            serde_json::json!({
                "changedFiles": [{
                    "fileName": abs_path.to_string_lossy(),
                    "textChanges": [{
                        "start": { "line": line, "offset": offset },
                        "end": { "line": line, "offset": offset },
                        "newText": new_text
                    }]
                }]
            }),
        )?;
        self.read_response(seq)?;
        Ok(())
    }

    /// Get semantic diagnostics (type errors) for a file.
    pub fn semantic_diagnostics(
        &mut self,
        file_path: &Path,
    ) -> Result<Vec<serde_json::Value>, TsServerError> {
        let abs_path = file_path.canonicalize().unwrap_or_else(|_| file_path.to_path_buf());
        let seq = self.send_request(
            "semanticDiagnosticsSync",
            serde_json::json!({
                "file": abs_path.to_string_lossy()
            }),
        )?;

        let response = self.read_response(seq)?;

        if let Some(body) = response.body {
            if let Some(arr) = body.as_array() {
                return Ok(arr.clone());
            }
        }
        Ok(Vec::new())
    }

    /// Reload file from disk (discard virtual changes).
    pub fn reload_file(&mut self, file_path: &Path) -> Result<(), TsServerError> {
        let abs_path = file_path.canonicalize().unwrap_or_else(|_| file_path.to_path_buf());
        let seq = self.send_request(
            "reload",
            serde_json::json!({
                "file": abs_path.to_string_lossy(),
                "tmpfile": abs_path.to_string_lossy()
            }),
        )?;
        self.read_response(seq)?;
        Ok(())
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// Type resolver implementation using tsserver.
pub struct TsServerTypeResolver {
    server: TsServer,
    failed: bool,
    opened_files: std::collections::HashSet<std::path::PathBuf>,
    check_cache: std::collections::HashMap<(std::path::PathBuf, String, String), bool>,
}

impl TsServerTypeResolver {
    pub fn new() -> Result<Self, TsServerError> {
        Ok(Self {
            server: TsServer::new()?,
            failed: false,
            opened_files: std::collections::HashSet::new(),
            check_cache: std::collections::HashMap::new(),
        })
    }

    pub fn failed(&self) -> bool {
        self.failed
    }

    fn ensure_file_open(&mut self, file_path: &Path) -> Result<(), TsServerError> {
        let canonical = file_path.canonicalize().unwrap_or_else(|_| file_path.to_path_buf());
        if !self.opened_files.contains(&canonical) {
            self.server.open_file(file_path).inspect_err(|_| self.failed = true)?;
            self.opened_files.insert(canonical);
        }
        Ok(())
    }

    #[cfg(test)]
    #[allow(clippy::cast_possible_truncation)]
    fn count_lines(file_path: &Path) -> u32 {
        std::fs::read_to_string(file_path).map(|s| s.lines().count() as u32).unwrap_or(1)
    }
}

/// Convert byte offset to (line, column) for tsserver.
/// Line and column are 1-based.
#[allow(clippy::cast_possible_truncation)]
pub fn byte_offset_to_line_col(source: &str, offset: u32) -> (u32, u32) {
    let mut line = 1u32;
    let mut col = 1u32;

    for (i, ch) in source.char_indices() {
        if i as u32 >= offset {
            return (line, col);
        }
        if ch == '\n' {
            line += 1;
            col = 1;
        } else {
            col +=
                u32::try_from(ch.len_utf16()).expect("a character uses at most two UTF-16 units");
        }
    }
    (line, col)
}

impl throw_trace_core::TypeResolver for TsServerTypeResolver {
    fn is_assignable_to(
        &mut self,
        file_path: &std::path::Path,
        thrown_type: &str,
        declared_type: &str,
    ) -> bool {
        if thrown_type == declared_type {
            return true;
        }

        let canonical_file = file_path.canonicalize().unwrap_or_else(|_| file_path.to_path_buf());
        let cache_key = (canonical_file, thrown_type.to_string(), declared_type.to_string());
        if let Some(&result) = self.check_cache.get(&cache_key) {
            return result;
        }

        if thrown_type.contains('|') {
            if let Some(types) =
                crate::jsdoc::split_throw_types(thrown_type).filter(|types| types.len() > 1)
            {
                let result =
                    types.iter().all(|ty| self.is_assignable_to(file_path, ty, declared_type));
                self.check_cache.insert(cache_key, result);
                return result;
            }
        }
        if declared_type.contains('|') {
            if let Some(types) =
                crate::jsdoc::split_throw_types(declared_type).filter(|types| types.len() > 1)
            {
                if types.iter().any(|ty| self.is_assignable_to(file_path, thrown_type, ty)) {
                    self.check_cache.insert(cache_key, true);
                    return true;
                }
            }
        }

        if self.ensure_file_open(file_path).is_err() {
            return thrown_type == declared_type;
        }

        let Ok(source) = std::fs::read_to_string(file_path) else {
            return false;
        };
        let Ok(end) = u32::try_from(source.len()) else {
            return false;
        };
        let (end_line, end_col) = byte_offset_to_line_col(&source, end);
        let check_line = u64::from(end_line) + 1;
        // A new block avoids collisions with user bindings; the newline also handles
        // files ending without a newline or with a trailing line comment.
        let check_code = format!("\n{{ const _typeCheck: {declared_type} = null! as {thrown_type}; void _typeCheck; }}\n");
        let check_end_line = u64::from(end_line)
            + u64::try_from(check_code.lines().count()).expect("line count fits u64");

        if self.server.update_open(file_path, end_line, end_col, &check_code).is_err() {
            self.failed = true;
            return thrown_type == declared_type;
        }

        let result = if let Ok(diagnostics) = self.server.semantic_diagnostics(file_path) {
            !diagnostics.iter().any(|diagnostic| {
                let line = diagnostic
                    .get("start")
                    .and_then(|start| start.get("line"))
                    .and_then(serde_json::Value::as_u64);
                line.is_some_and(|line| line >= check_line && line <= check_end_line)
            })
        } else {
            self.failed = true;
            thrown_type == declared_type
        };

        self.failed |= self.server.reload_file(file_path).is_err();

        self.check_cache.insert(cache_key, result);
        result
    }

    #[allow(clippy::cast_possible_truncation)]
    fn resolve_type(
        &mut self,
        file_path: &std::path::Path,
        span: throw_trace_core::Span,
    ) -> Option<String> {
        self.ensure_file_open(file_path).ok()?;

        let source = std::fs::read_to_string(file_path).ok()?;
        let throw_text = source.get(span.start as usize..span.end as usize)?;

        if !throw_text.starts_with("throw ") {
            return None;
        }

        let expr = throw_text.strip_prefix("throw ")?.trim_end_matches(';').trim();

        // For call expressions like `Foo.bar(args)`, query at the method name position
        // to get the return type. For simple identifiers, query at the end.
        let query_offset = if let Some(paren_pos) = expr.find('(') {
            span.start + 6 + paren_pos as u32 - 1
        } else {
            span.start + 6 + expr.len() as u32 - 1
        };
        let (line, col) = byte_offset_to_line_col(&source, query_offset);

        let display = self
            .server
            .quick_info(file_path, line, col)
            .inspect_err(|_| self.failed = true)
            .ok()??;

        type_from_quick_info(&display).map(normalize_type_display)
    }
}

fn normalize_type_display(display: &str) -> String {
    let mut result = String::new();
    let mut quote = None;
    let mut escaped = false;
    let mut whitespace = false;
    for ch in display.chars() {
        if let Some(delimiter) = quote {
            result.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == delimiter {
                quote = None;
            }
        } else if ch.is_whitespace() {
            whitespace = true;
        } else {
            if whitespace && !result.is_empty() {
                result.push(' ');
            }
            whitespace = false;
            if matches!(ch, '\'' | '"' | '`') {
                quote = Some(ch);
            }
            result.push(ch);
        }
    }
    result
}

fn type_from_quick_info(display: &str) -> Option<&str> {
    let mut delimiters = Vec::new();
    let mut quote = None;
    let mut escaped = false;
    let mut previous = None;
    for (offset, ch) in display.char_indices() {
        if let Some(delimiter) = quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == delimiter {
                quote = None;
            }
        } else {
            match ch {
                '\'' | '"' | '`' => quote = Some(ch),
                '(' => delimiters.push(')'),
                '[' => delimiters.push(']'),
                '{' => delimiters.push('}'),
                '<' => delimiters.push('>'),
                ')' | ']' | '}' | '>'
                    if delimiters.last() == Some(&ch) && !(ch == '>' && previous == Some('=')) =>
                {
                    delimiters.pop();
                }
                ':' if delimiters.is_empty() => return Some(display[offset + 1..].trim()),
                _ => {}
            }
        }
        previous = Some(ch);
    }
    None
}

pub fn which_tsserver() -> Result<String, TsServerError> {
    let node_modules_path = "node_modules/.bin/tsserver";
    if Path::new(node_modules_path).exists() {
        return Ok(node_modules_path.to_string());
    }

    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let path = dir.join("tsserver");
            if !path.is_file() {
                continue;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if !path.metadata().is_ok_and(|m| m.permissions().mode() & 0o111 != 0) {
                    continue;
                }
            }
            return Ok(path.to_string_lossy().into_owned());
        }
    }

    Err(TsServerError::NotFound)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use throw_trace_core::TypeResolver;

    #[test]
    fn quick_info_preserves_structured_types_and_method_returns() {
        assert_eq!(
            type_from_quick_info(
                "(parameter) value: { code: string | number; nested: { message: string } }"
            ),
            Some("{ code: string | number; nested: { message: string } }")
        );
        assert_eq!(
            type_from_quick_info("(method) Factory.create(input: string): { code: number }"),
            Some("{ code: number }")
        );
        assert_eq!(
            type_from_quick_info(
                "function create<F extends (value: string) => number>(fn: F): Error"
            ),
            Some("Error")
        );
    }

    #[test]
    #[ignore = "requires tsserver installed"]
    fn test_open_and_type_definition() {
        let mut server = TsServer::new().expect("tsserver should start");

        let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("tests/fixtures/type_alias.ts");

        server.open_file(&fixture).expect("open should succeed");

        // Line 9: "throw err" - get type of "err"
        let spans = server.type_definition(&fixture, 9, 9).expect("typeDefinition should succeed");

        // Should return ErrorA and ErrorB definitions
        assert_eq!(spans.len(), 2, "Union type should have 2 constituents");
    }

    #[test]
    #[ignore = "requires tsserver installed"]
    fn test_is_assignable_to_same_type() {
        let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("tests/fixtures/errors.ts");

        let mut resolver = TsServerTypeResolver::new().expect("resolver should start");
        assert!(resolver.is_assignable_to(&fixture, "ErrorA", "ErrorA"));
    }

    #[test]
    #[ignore = "requires tsserver installed"]
    fn test_is_assignable_to_union() {
        let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("tests/fixtures/errors.ts");

        let mut resolver = TsServerTypeResolver::new().expect("resolver should start");
        // ErrorA is assignable to MyErrorUnion (= ErrorA | ErrorB)
        assert!(resolver.is_assignable_to(&fixture, "ErrorA", "MyErrorUnion"));
    }

    #[test]
    #[ignore = "requires tsserver installed"]
    fn test_is_not_assignable_base_to_derived() {
        let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("tests/fixtures/inheritance.ts");

        let mut resolver = TsServerTypeResolver::new().expect("resolver should start");
        // BaseError is NOT assignable to DerivedError
        assert!(!resolver.is_assignable_to(&fixture, "BaseError", "DerivedError"));
    }

    #[test]
    #[ignore = "requires tsserver installed"]
    fn test_definition_returns_cross_file() {
        let mut server = TsServer::new().expect("tsserver should start");

        let fixture_b = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("tests/fixtures/cross_file/b.ts");

        let _fixture_a = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("tests/fixtures/cross_file/a.ts");

        server.open_file(&fixture_b).expect("open should succeed");

        // Line 4: "validate(input)" - get definition of "validate"
        // Position is at the start of "validate" identifier
        let spans = server.definition(&fixture_b, 4, 3).expect("definition should succeed");

        assert!(!spans.is_empty(), "Should return at least one definition");

        let def = &spans[0];
        assert!(def.file.ends_with("a.ts"), "Definition should point to a.ts, got: {}", def.file);
    }

    #[test]
    #[ignore = "requires tsserver installed"]
    fn test_reload_restores_virtual_edits_between_type_checks() {
        let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("tests/fixtures/errors.ts");
        let source = std::fs::read_to_string(&fixture).unwrap();
        let mut server = TsServer::new().expect("tsserver should start");
        server.open_file(&fixture).unwrap();
        let original = server.semantic_diagnostics(&fixture).unwrap();
        let line = TsServerTypeResolver::count_lines(&fixture) + 1;
        for _ in 0..2 {
            server.update_open(&fixture, line, 1, "const _restoreProbe: string = 123;\n").unwrap();
            let changed = server.semantic_diagnostics(&fixture).unwrap();
            assert!(changed.len() > original.len(), "virtual edit must introduce a type error");
            server.reload_file(&fixture).unwrap();
            assert_eq!(server.semantic_diagnostics(&fixture).unwrap(), original);
        }
        assert_eq!(std::fs::read_to_string(&fixture).unwrap(), source);
    }

    #[test]
    fn test_byte_offset_to_line_col() {
        let source = "line1\nline2\nline3";

        // Start of file
        assert_eq!(byte_offset_to_line_col(source, 0), (1, 1));

        // End of first line
        assert_eq!(byte_offset_to_line_col(source, 4), (1, 5));

        // Start of second line (after \n)
        assert_eq!(byte_offset_to_line_col(source, 6), (2, 1));

        // Middle of second line
        assert_eq!(byte_offset_to_line_col(source, 8), (2, 3));

        // Start of third line
        assert_eq!(byte_offset_to_line_col(source, 12), (3, 1));
    }
}
