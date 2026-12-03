//! vtsls pushes syntax and type diagnostics separately; an empty push can precede type checking.
use crate::{LspManager, Target, ts_file_moves::COMMAND};
use ide_core::{CancellationToken, Diagnostic, IdeError, IdeResult, LanguageId, Pos, Range, Severity};
use serde::Deserialize;
use serde_json::json;
use std::{path::Path, time::Duration};

pub(super) fn supports(target: &Target, language: &LanguageId) -> bool {
    target.server.config.tsserver_project
        && matches!(language.as_str(), "typescript" | "typescriptreact" | "javascript" | "javascriptreact")
        && target.caps().commands().iter().any(|name| name == COMMAND)
}

#[derive(Deserialize)]
struct Location {
    line: u32,
    offset: u32,
}

impl Location {
    fn position(&self) -> Pos {
        Pos::new(self.line.saturating_sub(1), self.offset.saturating_sub(1))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    start_location: Option<Location>,
    end_location: Option<Location>,
    message: String,
    category: String,
    code: u32,
    source: Option<String>,
    #[serde(default)]
    reports_deprecated: bool,
    #[serde(default)]
    reports_unnecessary: bool,
}

impl Report {
    fn diagnostic(self, server: &str) -> Diagnostic {
        let start = self.start_location.as_ref().map(Location::position).unwrap_or_default();
        let end = self.end_location.as_ref().map(Location::position).unwrap_or(start);
        Diagnostic {
            range: Range::new(start, end),
            severity: match self.category.as_str() {
                "error" => Severity::Error,
                "warning" => Severity::Warning,
                "suggestion" => Severity::Hint,
                _ => Severity::Info,
            },
            message: self.message,
            code: Some(self.code.to_string()),
            source: Some(self.source.unwrap_or_else(|| "ts".to_owned())),
            deprecated: self.reports_deprecated,
            unnecessary: self.reports_unnecessary,
            server: Some(server.to_owned()),
        }
    }
}

#[derive(Deserialize)]
struct Response {
    body: Option<Vec<Report>>,
    message: Option<String>,
}

impl LspManager {
    pub(super) async fn ts_diagnostics(
        &self,
        target: &Target,
        path: &Path,
        cancel: &CancellationToken,
        timeout: Duration,
    ) -> IdeResult<Vec<Diagnostic>> {
        let file = ide_core::ipc_path::to_ipc(path);
        let requests =
            ["syntacticDiagnosticsSync", "semanticDiagnosticsSync", "suggestionDiagnosticsSync"].map(|command| {
                let params =
                    json!({"command": COMMAND, "arguments": [command, {"file": file, "includeLinePosition": true}]});
                self.call::<_, Response>(target, "workspace/executeCommand", params, Some(cancel), timeout)
            });
        let mut diagnostics = Vec::new();
        for response in futures::future::try_join_all(requests).await? {
            let reports = response.body.ok_or_else(|| {
                IdeError::unavailable(
                    response.message.unwrap_or_else(|| "tsserver returned no diagnostic report".into()),
                )
            })?;
            diagnostics.extend(reports.into_iter().map(|report| report.diagnostic(&target.server.name)));
        }
        Ok(diagnostics)
    }
}
