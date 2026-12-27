//! Local OKF validation over the selected library's exact authored files.

use crate::{KnowledgeBase, MAX_TEXT_BYTES, admitted};
use anyhow::{Context, Result};
use knowledge_core::manifest::TextRoot;
use knowledge_storage::okf::{self, Check, Diagnostic, Report};
use std::io::{ErrorKind, Read};

impl KnowledgeBase {
    /// Validates a library-relative authored Markdown file under the declared text root and schema.
    /// This operation only reads authored files and does not require an index or provider.
    /// Invalid authored inputs yield a typed report. A missing library identity, manifest mismatch
    /// against this handle, unsupported manifest state, or I/O error selecting the requested file
    /// is returned as an operational error.
    pub fn validate_okf(&self, relative: &str, check: Check) -> Result<Report> {
        let (config, convention) = crate::storage::read_config_with_convention(&self.root)?;
        anyhow::ensure!(
            config.version == self.config.version
                && config.library_id == self.config.library_id
                && config.text_root == self.config.text_root,
            "library manifest identity or layout changed after opening handle"
        );
        let library_id = uuid::Uuid::parse_str(
            config
                .library_id
                .as_deref()
                .context("library has no native ID")?,
        )?;
        let text_root = match config.text_root {
            Some(TextRoot::Wiki) => "wiki",
            _ => "pages",
        };
        let prefix = format!("{text_root}/");
        let Some(path) = relative
            .strip_prefix(&prefix)
            .filter(|path| okf::is_page_path(path))
        else {
            return Ok(Report::rejected(
                library_id,
                Diagnostic {
                    code: "okf.invalid_path",
                    field: Some("path"),
                },
            ));
        };
        let page = admitted::source_file(self, relative)?;
        let page = match read_text(page, MAX_TEXT_BYTES, "body") {
            Ok(text) => text,
            Err(error) => return Ok(Report::rejected(library_id, error)),
        };
        let schema = match admitted::source_file(self, okf::SCHEMA_PATH) {
            Ok(file) => match read_text(file, okf::MAX_YAML_BYTES, "scope_schema") {
                Ok(text) => Some(text),
                Err(error) => return Ok(Report::rejected(library_id, error)),
            },
            Err(error)
                if error.chain().any(|cause| {
                    cause
                        .downcast_ref::<std::io::Error>()
                        .is_some_and(|error| error.kind() == ErrorKind::NotFound)
                        || cause.downcast_ref::<rustix::io::Errno>()
                            == Some(&rustix::io::Errno::NOENT)
                }) =>
            {
                None
            }
            Err(_) => {
                return Ok(Report::rejected(
                    library_id,
                    Diagnostic {
                        code: "scope_schema.unreadable",
                        field: Some("scope_schema"),
                    },
                ));
            }
        };
        Ok(okf::validate_with_convention(
            convention,
            library_id,
            path,
            &page,
            schema.as_deref(),
            check,
            |target| admitted::source_file(self, &format!("{text_root}/{target}")).is_ok(),
        ))
    }
}

/// Decodes a bounded input from its already selected descriptor without rewriting it.
fn read_text(file: std::fs::File, max: usize, field: &'static str) -> Result<String, Diagnostic> {
    let mut bytes = Vec::new();
    file.take(max as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Diagnostic {
            code: "okf.unreadable_input",
            field: Some(field),
        })?;
    if bytes.len() > max {
        return Err(Diagnostic {
            code: "okf.input_too_large",
            field: Some(field),
        });
    }
    String::from_utf8(bytes).map_err(|_| Diagnostic {
        code: "okf.invalid_utf8",
        field: Some(field),
    })
}
