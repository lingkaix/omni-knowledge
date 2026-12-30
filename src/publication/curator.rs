//! One exact, native-approved shell save over the existing confirmed integration.

use super::*;
use crate::{mcp_native::NativeQueryHost, native_service::governed_query};
use omni_service::{ErrorCode, RelativePath, authority::Permit};

/// One approved intent from the trusted native host for a single existing notebook page.
/// The held marker and directory bind this capability to the original library selection.
pub struct CuratorSave {
    kb: KnowledgeBase,
    policy: LocalHistoryPolicy,
    page_id: String,
    path: RelativePath,
    expected: Oid,
    body: String,
}

impl std::fmt::Debug for CuratorSave {
    /// Preserve the capability's opacity when embedding it in a host session.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("CuratorSave")
    }
}

/// Observed outcome of the one exact native-approved save.
#[derive(Debug, PartialEq, Eq)]
pub enum CuratorSaveOutcome {
    /// The returned version is the accepted integration, or the verified unchanged base.
    Saved {
        /// Accepted History revision that holds the returned content digest.
        version: Oid,
        /// SHA-256 of the complete authored bytes, including any header.
        content_digest: String,
        /// Whether this save made an accepted integration.
        changed: bool,
        /// Actual substitutions for this submission, even if the result equals the base.
        automatic_marks: Vec<okf::AutomaticMark>,
    },
    /// Competing bytes were preserved. The caller still owns the submitted draft.
    Conflict {
        /// Current accepted revision to identify in the editor's conflict UI.
        current_version: Oid,
    },
}

/// Fixed classifications for native save refusals without submitted content or paths.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CuratorSaveError {
    /// No matching current trusted owner selection.
    OwnerRequired,
    /// The target is outside the editable governed page set.
    NotAPage,
    /// Malformed request or invalid candidate content.
    Invalid,
    /// The submitted layout does not support a proven automatic substitution.
    AttributionUnsafe,
    /// The selected publication is missing or unavailable.
    Unavailable,
    /// The bounded operation cannot fit its allowance.
    BudgetExhausted,
    /// The shared execution lane is occupied.
    Busy,
    /// The configured History identity requires a current signer.
    SigningRequired,
    /// Actual durable state needs inspection before another save.
    Indeterminate,
}

impl CuratorSaveError {
    /// Return the stable local bridge error code.
    pub fn code(self) -> &'static str {
        match self {
            Self::OwnerRequired => "owner_required",
            Self::NotAPage => "not_a_page",
            Self::Invalid => "invalid",
            Self::AttributionUnsafe => okf::UNSAFE_ATTRIBUTION.code,
            Self::Unavailable => "unavailable",
            Self::BudgetExhausted => "budget_exhausted",
            Self::Busy => "busy",
            Self::SigningRequired => "signing_required",
            Self::Indeterminate => "indeterminate",
        }
    }
}

impl std::fmt::Display for CuratorSaveError {
    /// Format a fixed refusal without exposing the selected path or draft.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.code())
    }
}
impl std::error::Error for CuratorSaveError {}

impl CuratorSave {
    /// Check the native owner and page ID for a current editor selection without granting approval.
    /// The caller must also have a complete eligible page from the current governed read.
    pub fn can_bind(root: &Path, library_id: &str, page_id: &str) -> bool {
        editable_path(page_id).is_ok() && Self::selection(root, library_id).is_ok()
    }

    /// Open the selected owner for a readiness check or a native Save action.
    /// Reject a missing root marker even if library discovery finds an ancestor.
    fn selection(
        root: &Path,
        library_id: &str,
    ) -> std::result::Result<(KnowledgeBase, LocalHistoryPolicy), CuratorSaveError> {
        let kb = KnowledgeBase::open(root).map_err(|_| CuratorSaveError::Unavailable)?;
        if kb.root
            != root
                .canonicalize()
                .map_err(|_| CuratorSaveError::Unavailable)?
        {
            return Err(CuratorSaveError::OwnerRequired);
        }
        let policy = select_policy(&kb).map_err(|_| CuratorSaveError::OwnerRequired)?;
        if policy.context.library_id != library_id || !policy.context.writable {
            return Err(CuratorSaveError::OwnerRequired);
        }
        if policy.context.text_root != "pages" {
            return Err(CuratorSaveError::NotAPage);
        }
        Ok((kb, policy))
    }

    /// Bind exact save data after the native shell receives the human's Save action.
    /// Only trusted in-process callers can issue this capability. Binding performs no Git or home writes.
    pub fn bind(
        root: &Path,
        library_id: &str,
        page_id: &str,
        expected_version: &str,
        body: &str,
    ) -> std::result::Result<Self, CuratorSaveError> {
        if body.len() > CANDIDATE_LIMIT {
            return Err(CuratorSaveError::BudgetExhausted);
        }
        let path = editable_path(page_id)?;
        let expected = Oid::parse(expected_version).map_err(|_| CuratorSaveError::Invalid)?;
        let (kb, policy) = Self::selection(root, library_id)?;
        Ok(Self {
            kb,
            policy,
            page_id: page_id.to_owned(),
            path,
            expected,
            body: body.to_owned(),
        })
    }

    /// Match all fields of the exact native-approved intent before consuming it at the bridge.
    pub fn matches(&self, library: &str, page_id: &str, version: &str, body: &str) -> bool {
        self.policy.context.library_id == library
            && self.page_id == page_id
            && self.expected.as_str() == version
            && self.body == body
    }

    /// Consume this approval and return a proven result from the selected History and Storage owners.
    pub fn publish(self) -> std::result::Result<CuratorSaveOutcome, CuratorSaveError> {
        let kb = self.kb.clone();
        NativeQueryHost::with_notebook_scope(kb, |kb, permit, library| {
            with_history_claim(kb, "omni-curator-save", |policy, repo, scope| {
                self.check_selection(&policy)?;
                let local = LocalHistory::from_selected(kb, policy, repo, None, scope.claim)?;
                self.save(&local, permit, library, scope)
            })
        })
        .map_err(|error| classify(&error))
    }

    /// Confirm the held root and full policy still identify the original native selection.
    fn check_selection(&self, selected: &LocalHistoryPolicy) -> Result<()> {
        let original = self.policy.root.metadata()?;
        let current = selected.root.metadata()?;
        if (original.dev(), original.ino()) != (current.dev(), current.ino())
            || self.policy.marker != selected.marker
            || self.policy.current()? != selected.current()?
            || !selected.context.writable
        {
            return Err(CuratorSaveError::OwnerRequired.into());
        }
        Ok(())
    }

    /// Consume the approved text under the selected library permit and live History claim.
    /// Use the current publication for integration only if the approved page and rules stayed unchanged.
    /// Return the saved revision or a conflict. Missing proof or authority stops the save.
    fn save(
        self,
        local: &LocalHistory,
        permit: &Permit,
        library: &omni_service::Id,
        scope: &Scope<'_>,
    ) -> Result<CuratorSaveOutcome> {
        let snapshot = local
            .accepted_snapshot(scope)?
            .ok_or(CuratorSaveError::Unavailable)?;
        let base = snapshot.revision();
        let path = self.path.as_str();
        if base != &self.expected {
            let seen = local
                .accepted_snapshot_at(scope, &self.expected)?
                .ok_or(CuratorSaveError::Unavailable)?;
            if !local.history.accepted_paths_unchanged(
                seen.revision(),
                base,
                &[path, MARKER, okf::SCHEMA_PATH],
                scope.claim,
            )? {
                return conflict(local, scope);
            }
        }
        let base_body = governed_query::editable_body(
            &snapshot,
            local.convention(),
            permit,
            library,
            scope,
            &self.path,
        )?
        .ok_or(CuratorSaveError::NotAPage)?;
        let base_digest = hex::encode(Sha256::digest(base_body.as_bytes()));
        let actual = local.store.observe(path, scope)?;
        if actual
            .as_ref()
            .is_none_or(|version| version.digest != base_digest)
            || !local.check_accepted_head(scope, base)?
        {
            return conflict(local, scope);
        }
        if self.body == base_body {
            return Ok(CuratorSaveOutcome::Saved {
                version: base.clone(),
                content_digest: base_digest,
                changed: false,
                automatic_marks: Vec::new(),
            });
        }
        if okf::authored_header(&base_body).is_none() {
            return Err(CuratorSaveError::NotAPage.into());
        }
        let okf::AttributedPage {
            text: body,
            automatic_marks,
        } = local.attribute_candidate(
            path,
            self.body,
            base,
            &okf::Actor::Human("curator".to_owned()),
            okf::ReviewState::UserAuthored,
            None,
            scope,
        )?;
        if body.len() > CANDIDATE_LIMIT {
            return Err(CuratorSaveError::BudgetExhausted.into());
        }
        if body == base_body {
            return Ok(CuratorSaveOutcome::Saved {
                version: base.clone(),
                content_digest: base_digest,
                changed: false,
                automatic_marks,
            });
        }

        let id = Uuid::new_v4();
        let proposal_id = format!("ui-{id}");
        let operation = format!("ui-save-{id}");
        let digest = hex::encode(Sha256::digest(body.as_bytes()));
        let check_access = || -> Result<()> {
            snapshot.check()?;
            permit
                .check_path(library, &self.path)
                .map_err(|_| CuratorSaveError::NotAPage)?;
            Ok(())
        };
        let outcome: Result<CuratorSaveOutcome> = (|| {
            check_access()?;
            let proposal = local.publish_text_draft(
                TextDraft {
                    operation: &format!("ui-draft-{id}"),
                    proposal: &proposal_id,
                    base,
                    path,
                    text: body,
                    agent: None,
                    check: okf::Check::Existing,
                },
                scope,
            )?;
            let diff = local.history.proposal_diff(&proposal_id, scope.claim)?;
            if diff.is_outdated()
                || diff.expected_base.as_ref() != Some(base)
                || proposal.candidate.as_ref() != Some(&diff.proposal.candidate)
                || diff.comparison.affected_paths != [path]
            {
                return Err(Error::Conflict.into());
            }
            let candidate = local
                .history
                .read_optional_text_bounded(
                    &diff.proposal.candidate,
                    path,
                    CANDIDATE_LIMIT as u64,
                    scope.claim,
                )?
                .ok_or(CuratorSaveError::Indeterminate)?;
            if hex::encode(Sha256::digest(candidate.as_bytes())) != digest {
                return Err(CuratorSaveError::Indeterminate.into());
            }
            let confirmation = Confirmation {
                proposal_id,
                base: base.clone(),
                candidate: diff.proposal.candidate,
                diff_digest: diff.comparison.diff_digest,
            };
            check_access()?;
            let result = local.apply_confirmed(&operation, &confirmation, scope)?;
            match result.phase {
                Phase::SavedLocal if result.current_matches => {
                    let version = result
                        .prepared
                        .and_then(|prepared| prepared.candidate)
                        .ok_or(CuratorSaveError::Indeterminate)?;
                    Ok(CuratorSaveOutcome::Saved {
                        version,
                        content_digest: digest,
                        changed: true,
                        automatic_marks,
                    })
                }
                Phase::Conflict => Err(Error::Conflict.into()),
                _ => Err(CuratorSaveError::Indeterminate.into()),
            }
        })();
        match outcome {
            Err(ref error)
                if matches!(error.downcast_ref::<Error>(), Some(Error::Conflict))
                    || matches!(
                        error.downcast_ref::<knowledge_history::Error>(),
                        Some(knowledge_history::Error::Conflict)
                    ) =>
            {
                conflict(local, scope)
            }
            outcome => outcome,
        }
    }
}

/// Resolve a logical ID only inside the authored page bundle.
/// Current published eligibility decides whether the resulting Markdown file can be edited.
fn editable_path(page_id: &str) -> std::result::Result<RelativePath, CuratorSaveError> {
    let id = RelativePath::new(page_id).map_err(|_| CuratorSaveError::Invalid)?;
    if page_id.chars().any(char::is_control) {
        return Err(CuratorSaveError::Invalid);
    }
    let relative = format!("{}.md", id.as_str());
    if !okf::is_page_path(&relative) {
        return Err(CuratorSaveError::NotAPage);
    }
    RelativePath::new(format!("pages/{relative}")).map_err(|_| CuratorSaveError::Invalid)
}

/// Return the current accepted version without retrying or changing the losing draft.
fn conflict(local: &LocalHistory, scope: &Scope<'_>) -> Result<CuratorSaveOutcome> {
    let current = local
        .accepted_snapshot(scope)?
        .ok_or(CuratorSaveError::Indeterminate)?;
    Ok(CuratorSaveOutcome::Conflict {
        current_version: current.revision().clone(),
    })
}

/// Carry only fixed diagnostics over the bridge once the History work has settled.
fn classify(error: &anyhow::Error) -> CuratorSaveError {
    if let Some(error) = error.downcast_ref::<CuratorSaveError>() {
        return *error;
    }
    let history = match error.downcast_ref::<Error>() {
        Some(Error::Invalid) => return CuratorSaveError::Invalid,
        Some(Error::Context | Error::Unsupported) => return CuratorSaveError::NotAPage,
        Some(Error::Busy | Error::Waiting(_)) => return CuratorSaveError::Busy,
        Some(Error::History(history)) => Some(history),
        _ => error.downcast_ref::<knowledge_history::Error>(),
    };
    match history {
        Some(knowledge_history::Error::SigningRequired) => {
            return CuratorSaveError::SigningRequired;
        }
        Some(knowledge_history::Error::Capacity) => return CuratorSaveError::BudgetExhausted,
        Some(knowledge_history::Error::Busy) => return CuratorSaveError::Busy,
        _ => {}
    }
    match crate::mcp_native::notebook_error_code(error) {
        ErrorCode::NotExposed => CuratorSaveError::NotAPage,
        ErrorCode::NotFound => CuratorSaveError::Unavailable,
        ErrorCode::BudgetExhausted => CuratorSaveError::BudgetExhausted,
        ErrorCode::Busy => CuratorSaveError::Busy,
        _ => CuratorSaveError::Indeterminate,
    }
}
