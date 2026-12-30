//! Frozen native-owner ports for mechanical CLI/MCP adapters.
//!
//! Transport data is never authority. Establish the actual native `Owner`/`Selection`,
//! call `connect_selected` and obtain `native_scope` for the actual routed command.
//! Reuse the existing queue's real Claim and complete prepaid requirement; preserve Waiting.
//! Query responses retain their owning encoded bytes through the last transport consumer.
//! User-visible output uses `NativePublicationPlan`, its matching planned operation and `publish`;
//! raw M3 staging methods confer no destination authority. Keep the result/error owner in the
//! foreground until real native collection and settlement finish. No static residue is success.
//! Snapshot reads use `NativeTrustedArchive` and keep the same Claim live until the last reader.
//! Startup/watch refresh uses `prepare_corpus_refresh` and `activate_corpus`, then settles its
//! existing job only after the final source/tuple consumer. Foreground adapters below retain those owners.

pub use crate::native_service::{
    EncodedResponse, NativeAdmitted, NativeAdmittedError, NativeCorpusDraft, NativeCorpusError,
    NativeCorpusRetirement, NativeDerivedRecipe, NativeEpubMember, NativeEpubPlan,
    NativeFrozenReadPlan, NativeLibraryService, NativeProcessing, NativePublicationPlan,
    NativeQueryController, NativeQueryInputs, NativeRefreshJob, NativeSnapshotError,
    NativeSnapshotPolicy, NativeSnapshotRequest, NativeSource, NativeTrustedArchive,
    NativeTupleQuery, NativeVideoPlan,
};

pub use crate::native_service::governed_query::rules::{GovernedOperation, RuleScope};
pub use crate::native_service::governed_query::{NotebookAccess, NotebookCommand};

use crate::{
    KnowledgeBase, admitted,
    native_service::{
        IncompleteInventory, NativeJobPlan, NativeQueryLibraryInput, NativeTupleRead,
        governed_query,
    },
};
use anyhow::{Context, Result, bail};
use knowledge_core::{
    admission::{Account, Decision, Holding, Origin},
    backend::Budget,
    jobs::{Cancellation, Claim, Outcome, Priority, Reservation},
};
use knowledge_retrieval::Work;
use knowledge_storage::Preflight;
use omni_service::{
    self as wire,
    authority::{LocalPolicy, NativeAuthority, Owner, Session, TransportFacts},
};
use serde::Serialize;
use std::{
    io::{self, Write},
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const MIB: u64 = 1024 * 1024;
/// Automatic refresh bounds the local source count and original bytes hashed.
const LEGACY_MAX_FILES: u64 = 1_000;
const LEGACY_MAX_BYTES: u64 = QUERY_MAX_BYTES;
/// Allow a cold refresh to verify and reconcile the local inventory on a busy volume.
/// Foreground queries over a current tuple have their own deadline.
const LEGACY_MAX_MILLIS: u64 = 600_000;
/// Local refresh already bounds the source count. A foreground query also counts generated
/// shard members and repeated observations, so an independent object ceiling would vary with
/// partitioning. The byte, clock, and memory ceilings still apply, as do explicit Query budgets.
const QUERY_MAX_FILES: u64 = wire::MAX_SAFE_INTEGER;
/// Foreground Query admits 2 GiB of aggregate reads independently of its memory envelope.
const QUERY_MAX_BYTES: u64 = 2 * 1024 * MIB;
/// A 60_000 ms query claim stopped inside the walk. The deadline matches the
/// 90 s watch limit. MiniZip then finished in 68.6 s.
const QUERY_MAX_MILLIS: u64 = 180_000;
// One foreground product executor; this lock grants no source or queue authority.
static FOREGROUND: Mutex<()> = Mutex::new(());

fn policy(read_only: bool) -> LocalPolicy {
    LocalPolicy {
        mode: if read_only {
            wire::ExposureMode::ReadOnly
        } else {
            wire::ExposureMode::ReadWrite
        },
        sensitive: false,
        excluded_paths: vec![],
        transports: vec![wire::Transport::OwnerStdio],
        http_hosts: vec![],
        http_origins: vec![],
    }
}
fn reservation(memory_bytes: u64, temporary_bytes: u64) -> Reservation {
    Reservation {
        memory_bytes,
        temporary_bytes,
    }
}
#[derive(Debug)]
struct FaceRefusal(wire::ErrorCode, Option<wire::SearchMethod>);
impl std::fmt::Display for FaceRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "native query refused: {:?}", self.0)
    }
}
impl std::error::Error for FaceRefusal {}
/// Retain a native refusal code until the caller projects its own error envelope.
pub(crate) fn refusal(code: wire::ErrorCode) -> anyhow::Error {
    FaceRefusal(code, None).into()
}
pub(crate) fn holding(need: Reservation) -> Result<Holding> {
    match Account::current()?.reserve(need, Origin::BeforeVerification)? {
        Decision::Ready(value) => Ok(value),
        Decision::Waiting(_) => Err(refusal(wire::ErrorCode::Busy)),
    }
}
fn work(need: Reservation) -> Result<Work> {
    match Work::reserve(need, Origin::BeforeVerification)? {
        Decision::Ready(value) => Ok(value),
        Decision::Waiting(_) => Err(refusal(wire::ErrorCode::Busy)),
    }
}
fn code(error: &anyhow::Error) -> wire::ErrorCode {
    error
        .downcast_ref::<FaceRefusal>()
        .map_or_else(|| NativeTupleQuery::failure_code(error), |error| error.0)
}

/// Checks the foreground product's supported library format before any refresh work.
fn require_native_library(library: &KnowledgeBase) -> Result<()> {
    anyhow::ensure!(
        library.config.version == 2,
        "libraries created before 7852835 are pre-release format: re-run init and re-import; use a new empty library; inventory and preview remain available"
    );
    Ok(())
}

/// Foreground adapter over the existing selected owners, M1 producer and ONE native query queue.
/// Startup is an owner-launched local Refresh, before read-only agent requests are accepted.
pub struct NativeQueryHost {
    services: Vec<NativeLibraryService>,
    libraries: Vec<KnowledgeBase>,
    owner: Owner,
    session: Session,
    governed: Vec<bool>,
}
impl NativeQueryHost {
    /// Admit a standalone notebook CLI operation without activating a live corpus or MCP route.
    pub fn write_notebook_cli(
        kb: KnowledgeBase,
        command: NotebookCommand<'_>,
        json: bool,
        output: &mut impl Write,
    ) -> Result<()> {
        Self::write_notebook_checked(kb, command, json, output).map(drop)
    }

    /// Write through the notebook owner and retain its checks for delayed native delivery.
    /// Discard the output on error or when the returned access later fails.
    pub fn write_notebook_checked(
        kb: KnowledgeBase,
        command: NotebookCommand<'_>,
        json: bool,
        output: &mut impl Write,
    ) -> Result<NotebookAccess> {
        Self::with_notebook_scope(kb, |kb, permit, library| {
            governed_query::write_notebook(
                kb,
                permit,
                library,
                command,
                json,
                &mut |bytes, check| write_admitted(output, bytes, check),
            )
        })
    }

    /// Read redacted accepted history for one governed page through the existing native owners.
    pub fn read_accepted_history(
        kb: KnowledgeBase,
        path: &str,
    ) -> std::result::Result<
        crate::publication::LocalCommitPage,
        crate::publication::AcceptedHistoryError,
    > {
        Self::with_notebook_scope(kb, |kb, permit, library| {
            Ok(governed_query::accepted_history(kb, permit, library, path))
        })
        .map_err(governed_query::accepted_history_error)?
    }

    /// Hold the selected notebook's native read permit throughout a foreground operation.
    pub(crate) fn with_notebook_scope<T>(
        kb: KnowledgeBase,
        run: impl FnOnce(&KnowledgeBase, &wire::authority::Permit, &wire::Id) -> Result<T>,
    ) -> Result<T> {
        if !crate::publication::LocalHistory::governs(&kb)? {
            return Err(refusal(wire::ErrorCode::NotFound));
        }
        let host = Self::open(vec![kb], true)?;
        host.with_selected_notebook(0, run)
    }

    /// Run a Browse operation on a selected governed library without reopening its root.
    fn with_selected_notebook<T>(
        &self,
        index: usize,
        run: impl FnOnce(&KnowledgeBase, &wire::authority::Permit, &wire::Id) -> Result<T>,
    ) -> Result<T> {
        let kb = &self.libraries[index];
        let text_root = match kb
            .config
            .text_root
            .unwrap_or(knowledge_core::manifest::TextRoot::Wiki)
        {
            knowledge_core::manifest::TextRoot::Pages => "pages",
            knowledge_core::manifest::TextRoot::Wiki => "wiki",
        };
        let _serial = FOREGROUND
            .lock()
            .map_err(|_| refusal(wire::ErrorCode::Internal))?;
        let service = &self.services[index];
        let library = service.library_id();
        let browse = wire::Command::Browse {
            library_id: library.clone(),
            mount_id: None,
            path: wire::RootRelativePath::new(text_root)?,
            cursor: None,
            limit: wire::UnsignedInteger::new(1000)?,
        };
        let permit = service
            .native_scope(&self.session, &browse, None)
            .map_err(refusal)?;
        run(kb, &permit, library)
    }

    /// Select the actual local homes and their already published native corpora under agent policy.
    pub fn open(libraries: Vec<KnowledgeBase>, read_only: bool) -> Result<Self> {
        anyhow::ensure!(!libraries.is_empty(), "select a local library");
        libraries.iter().try_for_each(require_native_library)?;
        let _foreground = FOREGROUND
            .lock()
            .map_err(|_| refusal(wire::ErrorCode::Internal))?;
        let (_, owner) = NativeAuthority::new();
        let mut services = Vec::new();
        let mut selections = Vec::new();
        let mut governed = Vec::new();
        for library in &libraries {
            let selected = crate::publication::LocalHistory::governs(library)?;
            let mut local = policy(read_only);
            if selected {
                local.excluded_paths = crate::publication::LocalHistory::exclusions(library)?;
            }
            let (service, selection) =
                NativeLibraryService::ordinary_local_owned(library.clone(), local, &owner)?;
            governed.push(selected);
            services.push(service);
            selections.push(selection);
        }
        let session = owner
            .authority()
            .connect(&selections, TransportFacts::OwnerStdio)
            .map_err(refusal)?;
        Ok(Self {
            services,
            libraries,
            owner,
            session,
            governed,
        })
    }
    /// Actual selected library IDs, for request construction and labelled results only.
    pub fn library_ids(&self) -> Vec<wire::Id> {
        self.services
            .iter()
            .map(|s| s.library_id().clone())
            .collect()
    }
    /// Preserve the absent-owner refusal even when the client is probing tool availability.
    pub(crate) fn has_notebook(&self) -> bool {
        self.governed.contains(&true)
    }

    /// Resolve a direct read only within this session, never to an ordinary file corpus.
    fn governed_index(&self, library: &wire::Id) -> Result<usize> {
        let index = self
            .services
            .iter()
            .position(|service| service.library_id() == library)
            .ok_or_else(|| refusal(wire::ErrorCode::NotExposed))?;
        if !self.governed[index] {
            return Err(refusal(wire::ErrorCode::Unsupported));
        }
        Ok(index)
    }

    /// Deliver active notebook JSON under the selected Browse permit and snapshot.
    pub(crate) fn notebook(
        &self,
        library: &wire::Id,
        command: NotebookCommand<'_>,
        deliver: &mut governed_query::Deliver<'_>,
    ) -> Result<()> {
        self.with_selected_notebook(self.governed_index(library)?, |kb, permit, library| {
            governed_query::write_notebook(kb, permit, library, command, true, deliver).map(drop)
        })
    }

    /// Restrict canonical Query to a single accepted notebook and active page evidence.
    pub(crate) fn retrieval(
        &self,
        request: &wire::Request,
        deliver: &mut governed_query::Deliver<'_>,
    ) -> Result<()> {
        let wire::Command::Query { query } = &request.command else {
            return Err(refusal(wire::ErrorCode::InvalidRequest));
        };
        let [library] = query.library_ids.as_slice() else {
            return Err(refusal(wire::ErrorCode::InvalidRequest));
        };
        self.governed_index(library)?;
        if query.include_sources || query.include_inactive || query.image_query.is_some() {
            return Err(refusal(wire::ErrorCode::InvalidRequest));
        }
        self.with_query(request, |reply| match &reply.content {
            ReplyContent::Search {
                controller,
                encoded,
            } => deliver(encoded, &|started| controller.check_write(started)),
            ReplyContent::Error { code, .. } => Err(refusal(*code)),
        })
    }

    /// Run a published operation under the selected library's Query scope and foreground lock.
    pub(crate) fn governed_operation(
        &self,
        library: &wire::Id,
        operation: GovernedOperation<'_>,
        deliver: &mut governed_query::Deliver<'_>,
    ) -> Result<()> {
        let index = self.governed_index(library)?;
        let _foreground = FOREGROUND
            .lock()
            .map_err(|_| refusal(wire::ErrorCode::Internal))?;
        let request = foreground_query(
            std::slice::from_ref(library),
            "",
            "files",
            &[],
            1,
            false,
            false,
        )?;
        let wire::Command::Query { query } = &request.command else {
            unreachable!("foreground request is a query");
        };
        let permit = self.services[index]
            .native_scope(&self.session, &request.command, None)
            .map_err(refusal)?;
        governed_query::rules::execute(
            &self.libraries[index],
            permit,
            query,
            library,
            operation,
            deliver,
        )
    }

    /// Resolve a local stdio operation against the actual selected library and a read-only permit.
    /// An omitted ID means the primary owner-selected root, never a discovered path.
    pub(crate) fn stdio_scope(
        &self,
        library_id: Option<&wire::Id>,
    ) -> std::result::Result<(&KnowledgeBase, wire::authority::Permit), wire::ErrorCode> {
        let index = match library_id {
            Some(id) => self
                .services
                .iter()
                .position(|service| service.library_id() == id),
            None => Some(0),
        }
        .ok_or(wire::ErrorCode::NotExposed)?;
        let service = &self.services[index];
        let command = wire::Command::LibraryStatus {
            library_id: service.library_id().clone(),
        };
        let permit = service.native_scope(&self.session, &command, None)?;
        Ok((&self.libraries[index], permit))
    }
    /// Dispatch another frozen command through the original runtime, retaining its Delivery owner.
    pub fn dispatch(&self, frame: &[u8]) -> Result<wire::runtime::Delivery> {
        self.services[0]
            .dispatch(frame, &self.session)
            .map_err(anyhow::Error::new)
    }
    /// Deliver original non-query runtime results, retaining all Delivery owners through writes.
    /// Library discovery combines actual per-library dispatcher data under the SAME selection session.
    pub fn write_command_mcp(
        &self,
        request: &wire::Request,
        output: &mut impl Write,
        id: &serde_json::Value,
    ) -> Result<()> {
        let all = matches!(request.command, wire::Command::LibraryList {});
        let count = if all { self.services.len() } else { 1 };
        let _transport = work(reservation(
            (wire::MAX_CONTROL_FRAME_BYTES as u64)
                .checked_mul(count as u64)
                .and_then(|n| n.checked_mul(32))
                .context("command delivery quote overflow")?,
            0,
        ))?;
        let frame = serde_json::to_vec(request)?;
        let mut deliveries = Vec::new();
        let mut failure = None;
        let targets: Vec<_> = if all {
            self.services.iter().collect()
        } else {
            let target = command_library(&request.command)
                .and_then(|id| {
                    self.services
                        .iter()
                        .find(|service| service.library_id() == id)
                })
                .unwrap_or(&self.services[0]);
            vec![target]
        };
        for service in targets {
            match service.dispatch(&frame, &self.session) {
                Ok(delivery) => deliveries.push(delivery),
                Err(error) => {
                    failure = Some(error);
                    break;
                }
            }
        }
        let encoded = if let Some(error) = &failure {
            let code = match error {
                wire::runtime::RuntimeError::Admission(code) => *code,
                _ => wire::ErrorCode::InvalidRequest,
            };
            wire::encode_response(&error_response(request.request_id.clone(), code, None))?
        } else if all {
            let mut libraries = Vec::new();
            let mut refused = None;
            for delivery in &deliveries {
                delivery.check().map_err(refusal)?;
                let bytes = delivery.encode()?;
                let response = serde_json::from_slice::<wire::Response>(&bytes)?;
                match response.result {
                    wire::Result::Libraries {
                        libraries: mut selected,
                    } => libraries.append(&mut selected),
                    other => {
                        refused = Some(other);
                        break;
                    }
                }
            }
            wire::encode_response(&wire::Response {
                wire_version: 1,
                request_id: request.request_id.clone(),
                result: refused.unwrap_or(wire::Result::Libraries { libraries }),
            })?
        } else {
            deliveries[0].encode()?
        };
        let is_error = matches!(
            serde_json::from_slice::<wire::Response>(&encoded)?.result,
            wire::Result::Error { .. }
        );
        let mut checked = CommandWrite {
            output,
            deliveries: &deliveries,
        };
        checked.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":")?;
        serde_json::to_writer(&mut checked, id)?;
        checked.write_all(b",\"result\":{\"content\":[{\"type\":\"text\",\"text\":")?;
        serde_json::to_writer(&mut checked, std::str::from_utf8(&encoded)?)?;
        checked.write_all(b"}],\"structuredContent\":")?;
        checked.write_all(&encoded)?;
        writeln!(checked, ",\"isError\":{is_error}}}}}")?;
        checked.flush()?;
        drop((encoded, failure, deliveries));
        Ok(())
    }
    /// Execute and deliver synchronously while every input, Claim and error owner stays foreground.
    pub fn with_query<T>(
        &self,
        request: &wire::Request,
        deliver: impl FnOnce(&mut NativeQueryReply<'_>) -> Result<T>,
    ) -> Result<T> {
        self.with_query_path(request, None, deliver)
    }
    /// Use the same Query owner while restricting metadata to the requested preview path.
    pub(crate) fn with_read_query<T>(
        &self,
        request: &wire::Request,
        path: &str,
        deliver: impl FnOnce(&mut NativeQueryReply<'_>) -> Result<T>,
    ) -> Result<T> {
        self.with_query_path(request, Some(path), deliver)
    }
    /// Shared foreground execution; a local predicate changes neither admission nor authority.
    fn with_query_path<T>(
        &self,
        request: &wire::Request,
        metadata_path: Option<&str>,
        deliver: impl FnOnce(&mut NativeQueryReply<'_>) -> Result<T>,
    ) -> Result<T> {
        let _serial = FOREGROUND
            .lock()
            .map_err(|_| refusal(wire::ErrorCode::Internal))?;
        let wire::Command::Query { query: search } = &request.command else {
            bail!("query command required")
        };
        // This actual bounded write window is paid before input inspection and Claim execution.
        let transport = work(reservation(32 * 1024, 0))?;
        let selected: Vec<_> = self
            .services
            .iter()
            .filter(|s| search.library_ids.contains(s.library_id()))
            .collect();
        let governed = self
            .services
            .iter()
            .zip(&self.governed)
            .any(|(service, governed)| {
                *governed && search.library_ids.contains(service.library_id())
            });
        if governed {
            let result = (|| {
                if metadata_path.is_some() || selected.len() != 1 || search.library_ids.len() != 1 {
                    return Err(refusal(wire::ErrorCode::Unsupported));
                }
                if search.methods.contains(&wire::SearchMethod::Semantic) {
                    return Err(FaceRefusal(
                        wire::ErrorCode::ProviderUnavailable,
                        Some(wire::SearchMethod::Semantic),
                    )
                    .into());
                }
                let service = selected[0];
                let kb = self
                    .libraries
                    .iter()
                    .find(|library| {
                        library.config.library_id.as_deref() == Some(service.library_id().as_str())
                    })
                    .context(FaceRefusal(wire::ErrorCode::NotExposed, None))?;
                let permit = service
                    .native_scope(&self.session, &request.command, None)
                    .map_err(refusal)?;
                governed_query::execute(kb, permit, search, service.library_id())
            })();
            return match result {
                Ok(mut view) => {
                    order_bm25_delivery(&mut view.result);
                    let search = match view.checked() {
                        Ok(search) => search,
                        Err(error) => {
                            return deliver(&mut NativeQueryReply::error(
                                request.request_id.clone(),
                                &error,
                                transport,
                            ));
                        }
                    };
                    let encoded = match wire::encode_response(&wire::Response {
                        wire_version: 1,
                        request_id: request.request_id.clone(),
                        result: wire::Result::Search {
                            search: Box::new(search.clone()),
                        },
                    }) {
                        Ok(encoded) => encoded,
                        Err(error) => {
                            let code = if error == wire::CodecError::FrameTooLarge {
                                wire::ErrorCode::BudgetExhausted
                            } else {
                                wire::ErrorCode::Internal
                            };
                            let error = refusal(code).context(error);
                            return deliver(&mut NativeQueryReply::error(
                                request.request_id.clone(),
                                &error,
                                transport,
                            ));
                        }
                    };
                    let result = deliver(&mut NativeQueryReply {
                        request_id: request.request_id.clone(),
                        content: ReplyContent::Search {
                            controller: &view,
                            encoded: &encoded,
                        },
                        libraries: &self.libraries,
                        read_context: None,
                        _transport: transport,
                    });
                    if result.is_ok() {
                        view.delivered();
                    }
                    result
                }
                Err(error) if error.is::<OwnedClaim>() => Err(error),
                Err(error) => deliver(&mut NativeQueryReply::error(
                    request.request_id.clone(),
                    &error,
                    transport,
                )),
            };
        }
        let setup = (|| {
            anyhow::ensure!(
                selected.len() == search.library_ids.len(),
                FaceRefusal(wire::ErrorCode::NotExposed, None)
            );
            let first = selected
                .first()
                .context(FaceRefusal(wire::ErrorCode::NotExposed, None))?;
            let permit = first
                .native_scope(&self.session, &request.command, None)
                .map_err(refusal)?;
            // This host has no native model selection. Refuse at that actual capability boundary,
            // before opening inputs; configured provider strings are never model capabilities.
            if search.methods.contains(&wire::SearchMethod::Semantic) {
                return Err(FaceRefusal(
                    wire::ErrorCode::ProviderUnavailable,
                    Some(wire::SearchMethod::Semantic),
                )
                .into());
            }
            let bindings: Vec<_> = selected.iter().map(|s| (*s, "wiki")).collect();
            let need = NativeQueryInputs::requirement(&permit, &bindings)?;
            anyhow::ensure!(
                need.memory_bytes
                    .checked_add(32 * 1024)
                    .is_some_and(|n| n <= search.budget.max_memory_bytes.get()),
                FaceRefusal(wire::ErrorCode::BudgetExhausted, None)
            );
            let descriptor = work(NativeTupleQuery::metadata_requirement())?;
            let mut plans = Vec::new();
            for service in &selected {
                let need = service.query_inventory_requirement(&permit, "wiki")?;
                let reader = work(NativeTupleRead::requirement())?;
                let inventory = holding(need)?;
                plans.push(NativeQueryLibraryInput::new(
                    service,
                    &self.owner,
                    "wiki",
                    None,
                    reader,
                    inventory,
                ));
            }
            // Holding is immediately consumed by the owning constructor; partial plans own refunds.
            let scratch = holding(reservation(4 * MIB, 0))?;
            Ok((permit, plans, scratch, descriptor))
        })();
        let (permit, plans, scratch, descriptor) = match setup {
            Ok(value) => value,
            Err(error) => {
                return deliver(&mut NativeQueryReply::error(
                    request.request_id.clone(),
                    &error,
                    transport,
                ));
            }
        };
        let inputs = NativeQueryInputs::open(permit, plans, scratch, descriptor);
        let query = match inputs.finish() {
            Ok(query) => query,
            Err(inputs) => {
                let error = inputs.failure().context("native query inputs retained")?;
                return deliver(&mut NativeQueryReply::error(
                    request.request_id.clone(),
                    error,
                    transport,
                ));
            }
        };
        let requirement = match query.requirement_all() {
            Ok(value) => value,
            Err(error) => {
                return deliver(&mut NativeQueryReply::error(
                    request.request_id.clone(),
                    &error,
                    transport,
                ));
            }
        };
        let usage = Account::current()?.queue().usage()?;
        if usage.pending != 0 || usage.unsettled != 0 {
            let error = refusal(wire::ErrorCode::Busy);
            return deliver(&mut NativeQueryReply::error(
                request.request_id.clone(),
                &error,
                transport,
            ));
        }
        let submitted = match query.submit(NativeJobPlan {
            operation_id: request.request_id.as_str(),
            job_id: request.request_id.as_str(),
            budget: Budget {
                max_files: search.budget.max_files.get(),
                max_bytes: search.budget.max_bytes.get(),
                max_millis: search.budget.max_millis.get(),
                max_memory_bytes: requirement.memory_bytes,
            },
            reservation: requirement,
            priority: Priority::Normal,
            max_attempts: 1,
        }) {
            Ok(value) => value,
            Err(error) => {
                return deliver(&mut NativeQueryReply::error(
                    request.request_id.clone(),
                    &error,
                    transport,
                ));
            }
        };
        let account = Account::current()?;
        let Some(claim) = account.queue().claim(Instant::now())? else {
            // Waiting remains an actual queued owner through delivery. This foreground invocation
            // then cancels its unstarted work explicitly; it never reports execution or settlement.
            let error = refusal(wire::ErrorCode::Busy);
            let result = deliver(&mut NativeQueryReply::error(
                request.request_id.clone(),
                &error,
                transport,
            ));
            account.queue().cancel(submitted.job, query.key())?;
            account.queue().retire(submitted.job, query.key())?;
            return result;
        };
        if claim.job() != submitted.job {
            account.queue().cancel(submitted.job, query.key())?;
            account.queue().retire(submitted.job, query.key())?;
            return Err(retain_unexpected_claim(claim));
        }
        let claim = Arc::new(claim);
        let started = if let Some(path) = metadata_path {
            query.start_read_controller(claim.clone(), path)
        } else {
            query.start_controller(claim.clone())
        };
        let mut controller = match started {
            Ok(controller) => controller,
            Err(error) => {
                let delivered = deliver(&mut NativeQueryReply::error(
                    request.request_id.clone(),
                    &error,
                    transport,
                ));
                let claim = Arc::try_unwrap(claim).map_err(|claim| OwnedClaim(Some(claim)))?;
                account
                    .queue()
                    .settle(&claim, query.key(), Outcome::Partial)?;
                account.queue().retire(submitted.job, query.key())?;
                return delivered;
            }
        };
        let mut completed = controller.failure().is_none();
        let delivered = if let Some(error) = controller.failure() {
            deliver(&mut NativeQueryReply::error(
                request.request_id.clone(),
                error,
                transport,
            ))
        } else {
            controller.order_bm25_delivery();
            match controller.encode_response(request.request_id.clone()) {
                Ok(encoded) => deliver(&mut NativeQueryReply {
                    request_id: request.request_id.clone(),
                    content: ReplyContent::Search {
                        controller: &controller,
                        encoded: &encoded,
                    },
                    libraries: &self.libraries,
                    read_context: Some((self, &request.command)),
                    _transport: transport,
                }),
                Err(error) => {
                    completed = false;
                    deliver(&mut NativeQueryReply::error(
                        request.request_id.clone(),
                        &error,
                        transport,
                    ))
                }
            }
        };
        // The callback and encoded Work have ended. Finish the actual retained source/page owners
        // before ending the execution Claim, including write/flush failures.
        let (returned, alias) = controller
            .finish()
            .map_err(|owner| OwnedController(Some(owner)))?;
        drop((returned, alias));
        let claim = Arc::try_unwrap(claim).map_err(|claim| OwnedClaim(Some(claim)))?;
        account.queue().settle(
            &claim,
            query.key(),
            if completed && delivered.is_ok() {
                Outcome::Completed
            } else {
                Outcome::Partial
            },
        )?;
        account.queue().retire(submitted.job, query.key())?;
        drop((query, claim));
        delivered
    }
}

/// Classify a notebook CLI failure while preserving its actual owning error.
pub fn notebook_error_code(error: &anyhow::Error) -> wire::ErrorCode {
    match error.downcast_ref::<knowledge_storage::Error>() {
        Some(knowledge_storage::Error::Context | knowledge_storage::Error::Unsupported) => {
            wire::ErrorCode::NotExposed
        }
        Some(knowledge_storage::Error::Indeterminate | knowledge_storage::Error::Recovery) => {
            wire::ErrorCode::Indeterminate
        }
        Some(knowledge_storage::Error::History(knowledge_history::Error::Capacity)) => {
            wire::ErrorCode::BudgetExhausted
        }
        _ => code(error),
    }
}

/// Owning cleanup refusal stays in the original foreground error; it is never stringified away.
struct OwnedController(Option<Box<NativeQueryController>>);
impl std::fmt::Debug for OwnedController {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OwnedController")
    }
}
impl std::fmt::Display for OwnedController {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("native query consumers remain live")
    }
}
impl std::error::Error for OwnedController {}
impl Drop for OwnedController {
    fn drop(&mut self) {
        drop(self.0.take());
    }
}
struct OwnedClaim(Option<Arc<Claim>>);

/// Keep an unexpected native queue claim attached to the owning terminal error.
pub(crate) fn retain_unexpected_claim(claim: Claim) -> anyhow::Error {
    OwnedClaim(Some(Arc::new(claim))).into()
}
impl std::fmt::Debug for OwnedClaim {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OwnedClaim")
    }
}
impl std::fmt::Display for OwnedClaim {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("native query Claim remains retained")
    }
}
impl std::error::Error for OwnedClaim {}
impl Drop for OwnedClaim {
    fn drop(&mut self) {
        drop(self.0.take());
    }
}

/// The result of one reader refresh with embeddings disabled.
#[derive(Debug, PartialEq, Eq)]
pub struct LexicalRefresh {
    /// True once the complete new generation has been selected durably.
    pub complete: bool,
    /// Whether embedding work was enabled. Lexical refresh always reports false.
    pub embeddings: bool,
    /// Admitted files in the generation this call published.
    ///
    /// Zero when this call did not publish a generation. Search keeps the previous selector.
    pub files: usize,
}

/// Refreshes one local library within the caller's wall-time budget using the native owner.
///
/// A budget refusal or incomplete inventory returns an incomplete result with the previous selector.
/// Embeddings stay off. `files` counts the generation this call published.
pub fn refresh_lexical(root: &Path, max_millis: u64) -> Result<LexicalRefresh> {
    let result = index_local(root, max_millis, false);
    let (complete, files) = match result {
        Ok(report) => (true, report.files),
        Err(error) if refresh_budget_refused(&error) || error.is::<IncompleteInventory>() => {
            (false, 0)
        }
        Err(error) => return Err(error),
    };
    Ok(LexicalRefresh {
        complete,
        embeddings: false,
        files,
    })
}

/// Indexes the selected CLI library through its existing lexical or embedding owner.
pub fn index_cli(
    library: &KnowledgeBase,
    options: &crate::IndexOptions,
) -> Result<crate::IndexReport> {
    if options.embeddings {
        run_governed(library, GovernedOperation::Refresh, &mut io::sink())?;
        return library.index(options);
    }
    // Reuse the explicit marker upgrade for older editable version-2 libraries.
    if library.config.library_id.is_none() {
        let _lock = library.writer_lock()?;
        crate::storage::identity_for_index(library)?;
    }
    let current = KnowledgeBase::open(&library.root)?;
    run_governed(&current, GovernedOperation::Refresh, &mut io::sink())?;
    index_local(&current.root, LEGACY_MAX_MILLIS, true)
}

/// Uses the governed library's current path restrictions for local index operations.
fn local_index_policy(library: &KnowledgeBase, read_only: bool) -> Result<LocalPolicy> {
    let mut local = policy(read_only);
    if crate::publication::LocalHistory::governs(library)? {
        local.excluded_paths = crate::publication::LocalHistory::exclusions(library)?;
    }
    Ok(local)
}

/// Opens the existing native index for local metadata inspection with no refresh or original read.
pub fn open_index_metadata(
    library: &KnowledgeBase,
) -> Result<Option<crate::native_service::NativeTupleRead>> {
    if library.config.version != 2 || library.config.library_id.is_none() {
        return Ok(None);
    }
    let (service, owner, selection) =
        NativeLibraryService::ordinary_local(library.clone(), local_index_policy(library, true)?)?;
    let session = service
        .connect_selected(&selection, TransportFacts::OwnerStdio)
        .map_err(refusal)?;
    let request = foreground_query(
        &[service.library_id().clone()],
        "",
        "files",
        &[],
        1,
        false,
        false,
    )?;
    let permit = service
        .native_scope(&session, &request.command, None)
        .map_err(refusal)?;
    let tuple = match service.open_corpus_tuple(
        &owner,
        permit,
        work(crate::native_service::NativeTupleRead::requirement())?,
    ) {
        Ok(tuple) => tuple,
        Err(error) if crate::native_service::NativeTupleRead::selection_missing(&error) => {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    if let Ok(modified) =
        std::fs::metadata(library.root.join(".omni/current.json")).and_then(|meta| meta.modified())
        && modified.duration_since(std::time::UNIX_EPOCH)?.as_millis()
            > u128::from(tuple.indexed_at()?)
    {
        return Ok(None);
    }
    Ok(Some(tuple))
}

/// Reads status from the same index selection used by local and legacy MCP list operations.
pub fn index_status(library: &KnowledgeBase) -> Result<serde_json::Value> {
    match open_index_metadata(library)? {
        Some(index) => index.index_status(library),
        None => library.status(),
    }
}

/// Opens the same selected-root owner for direct index and reader refresh.
fn index_local(root: &Path, max_millis: u64, explicit: bool) -> Result<crate::IndexReport> {
    let deadline = refresh_deadline(max_millis)?;
    let library = KnowledgeBase::open(root)?;
    require_native_library(&library)?;
    remaining_refresh_millis(deadline, Instant::now())?;
    let _foreground = FOREGROUND
        .lock()
        .map_err(|_| refusal(wire::ErrorCode::Internal))?;
    remaining_refresh_millis(deadline, Instant::now())?;
    let (_, owner) = NativeAuthority::new();
    let local = if explicit {
        local_index_policy(&library, false)?
    } else {
        policy(false)
    };
    let (service, selection) = NativeLibraryService::ordinary_local_owned(library, local, &owner)?;
    let session = service
        .connect_selected(&selection, TransportFacts::OwnerStdio)
        .map_err(refusal)?;
    run_refresh(&service, &owner, &session, deadline, false, explicit)?
        .context("explicit index did not publish a generation")
}

/// Converts the caller's finite wall allowance into the shared monotonic deadline.
fn refresh_deadline(max_millis: u64) -> Result<Instant> {
    wire::UnsignedInteger::new(max_millis)?;
    Instant::now()
        .checked_add(Duration::from_millis(max_millis))
        .context("refresh deadline overflow")
}

/// Quotes a whole-millisecond phase against the same caller deadline.
fn remaining_refresh_millis(deadline: Instant, now: Instant) -> Result<u64> {
    let remaining = u64::try_from(deadline.saturating_duration_since(now).as_millis())?;
    anyhow::ensure!(remaining > 0, admitted::Stopped(Cancellation::Deadline));
    Ok(remaining)
}

/// Recognizes typed resource and wall-time refusals through the native error chain.
fn refresh_budget_refused(error: &anyhow::Error) -> bool {
    use knowledge_processing::worker::WorkerFailure;
    code(error) == wire::ErrorCode::BudgetExhausted
        || error.chain().any(|cause| {
            matches!(
                cause.downcast_ref::<admitted::Stopped>(),
                Some(admitted::Stopped(Cancellation::Deadline))
            ) || cause.downcast_ref::<WorkerFailure>() == Some(&WorkerFailure::Deadline)
        })
}

/// Reconciles and activates once. Automatic startup alone may reuse a current tuple.
fn run_refresh(
    service: &NativeLibraryService,
    owner: &Owner,
    session: &Session,
    deadline: Instant,
    skip_if_current: bool,
    explicit: bool,
) -> Result<Option<crate::IndexReport>> {
    // Explicit index streams all admitted originals under the same fixed working memory.
    // Implicit foreground refresh keeps its existing workload ceilings.
    let (max_files, max_bytes) = if explicit {
        (wire::MAX_SAFE_INTEGER, u64::MAX)
    } else {
        (LEGACY_MAX_FILES, LEGACY_MAX_BYTES)
    };
    let max_millis = remaining_refresh_millis(deadline, Instant::now())?;
    let request = wire::decode_request(&serde_json::to_vec(
        &serde_json::json!({"wire_version":1,"request_id":"native-refresh","command":{"op":"refresh","library_id":service.library_id(),"mount_ids":[],"verification":"full_hash","embeddings":false,"operation_id":"native-refresh","budget":{"max_files":max_files,"max_bytes":max_bytes.to_string(),"max_millis":max_millis,"max_memory_bytes":"536870912"}}}),
    )?)?;
    let permit = service
        .native_scope(session, &request.command, None)
        .map_err(refusal)?;
    if skip_if_current && service.published_corpus_current(&permit) {
        return Ok(None);
    }
    let max_millis = remaining_refresh_millis(deadline, Instant::now())?;
    // Reconciliation groups all admitted names before it resolves moves and hard links.
    let listing_memory = if explicit { 64 * MIB } else { 8 * MIB };
    let mut scratch = holding(reservation(listing_memory, 16 * MIB))?;
    let context = match holding(reservation(2 * MIB, 0)) {
        Ok(value) => value,
        Err(error) => {
            scratch.finish()?;
            return Err(error);
        }
    };
    let inventory = service.reconcile_inventory(
        owner,
        permit.clone(),
        "wiki",
        context,
        &Preflight {
            holding: &scratch,
            budget: Budget {
                max_files,
                max_bytes,
                max_millis,
                max_memory_bytes: listing_memory,
            },
        },
    );
    scratch.finish()?;
    let (inventory, _) = inventory?;
    let job = service.prepare_corpus_refresh(
        owner,
        permit,
        inventory,
        None,
        holding(NativeRefreshJob::metadata_requirement())?,
    )?;
    let need = job.corpus_requirement()?;
    let claim_start = Instant::now();
    let max_millis = remaining_refresh_millis(deadline, claim_start)?;
    let Some(claim) = job.claim_foreground(
        NativeJobPlan {
            operation_id: "native-refresh",
            job_id: "native-refresh",
            budget: Budget {
                max_files,
                max_bytes,
                max_millis,
                max_memory_bytes: 512 * MIB,
            },
            reservation: reservation(need.memory_bytes.max(256 * MIB), need.temporary_bytes),
            priority: Priority::Normal,
            max_attempts: 1,
        },
        claim_start,
    )?
    else {
        bail!(FaceRefusal(wire::ErrorCode::Busy, None))
    };
    let (draft, outcome, failure) = match job.activate_corpus(claim, |_| {}) {
        Ok((draft, _)) => (draft, Outcome::Completed, None),
        Err(error) => {
            let (draft, cause) = error.into_parts();
            if refresh_budget_refused(&cause) {
                if draft.publication_is_durable() {
                    // The selector already committed. Optional old-data retirement can wait.
                    (draft, Outcome::Completed, None)
                } else {
                    (draft, Outcome::Partial, Some(cause))
                }
            } else {
                (draft, Outcome::Failed, Some(cause))
            }
        }
    };
    let report = if failure.is_none() {
        Some(draft.index_report())
    } else {
        None
    };
    draft.finish_foreground(outcome)?;
    match failure {
        Some(error) => Err(error),
        None => report.transpose(),
    }
}

/// A borrowed search result whose actual input owners recheck delivery.
trait SearchDelivery {
    /// Return the response only while its live scope and retained evidence remain current.
    fn search_result(&self) -> Result<&wire::SearchResult>;

    /// Check output authority. Ordinary file queries have no publication boundary.
    fn check_write(&self, _started: bool) -> Result<()> {
        self.search_result().map(|_| ())
    }

    /// Borrow a checked prefix notice. Governed publications do not use local text limits.
    fn index_notice(&self) -> Result<&str> {
        Ok("")
    }
}

/// Sort the retained BM25 hits by displayed score within each library and preserve original ties.
/// Selection and fusion already ran with their own partition ranks.
pub(crate) fn order_bm25_delivery(result: &mut wire::SearchResult) {
    if result.applied.methods.as_slice() != [wire::SearchMethod::Bm25] {
        return;
    }
    for group in &mut result.groups {
        group.files.sort_unstable_by(|left, right| {
            let left_score = left.score.map_or(0.0, |score| score.get());
            let right_score = right.score.map_or(0.0, |score| score.get());
            right_score
                .total_cmp(&left_score)
                .then_with(|| left.rank.get().cmp(&right.rank.get()))
        });
        for (index, file) in group.files.iter_mut().enumerate() {
            file.rank = wire::PositiveInteger::new(index as u64 + 1).expect("bounded result rank");
        }
    }
}
impl SearchDelivery for NativeQueryController {
    fn search_result(&self) -> Result<&wire::SearchResult> {
        NativeQueryController::search_result(self)
    }
    fn index_notice(&self) -> Result<&str> {
        NativeQueryController::index_notice(self)
    }
}
impl SearchDelivery for governed_query::PublishedDelivery {
    fn search_result(&self) -> Result<&wire::SearchResult> {
        self.checked()
    }

    /// Delegate the first-byte decision to the owner of the ranked revision.
    fn check_write(&self, started: bool) -> Result<()> {
        self.check_write(started)
    }
}

enum ReplyContent<'a> {
    Search {
        controller: &'a dyn SearchDelivery,
        encoded: &'a [u8],
    },
    Error {
        cause: &'a anyhow::Error,
        code: wire::ErrorCode,
        method: Option<wire::SearchMethod>,
    },
}
/// Borrowed foreground delivery: the host retains every native owner until this consumer ends.
pub struct NativeQueryReply<'a> {
    request_id: wire::Id,
    content: ReplyContent<'a>,
    libraries: &'a [KnowledgeBase],
    read_context: Option<(&'a NativeQueryHost, &'a wire::Command)>,
    _transport: Work,
}
impl<'a> NativeQueryReply<'a> {
    fn error(request_id: wire::Id, cause: &'a anyhow::Error, transport: Work) -> Self {
        Self {
            request_id,
            content: ReplyContent::Error {
                cause,
                code: code(cause),
                method: cause
                    .downcast_ref::<FaceRefusal>()
                    .and_then(|error| error.1)
                    .or_else(|| NativeTupleQuery::failure_method(cause)),
            },
            libraries: &[],
            read_context: None,
            _transport: transport,
        }
    }
    /// Whether native execution refused, independent of JSON-RPC framing success.
    pub fn is_error(&self) -> bool {
        matches!(self.content, ReplyContent::Error { .. })
    }
    /// Owning refusal when this reply is an error. Search replies have none.
    pub fn error_cause(&self) -> Option<&'a anyhow::Error> {
        match &self.content {
            ReplyContent::Error { cause, .. } => Some(*cause),
            ReplyContent::Search { .. } => None,
        }
    }
    /// Deliver a bounded preview and Query's canonical source record under the same live guards.
    pub fn write_read_mcp(
        &mut self,
        output: &mut impl Write,
        id: &serde_json::Value,
        path: &str,
    ) -> Result<()> {
        let ReplyContent::Search { controller, .. } = &mut self.content else {
            return self.write_mcp(output, id, true);
        };
        let result = controller
            .search_result()
            .context("preview metadata scope")?;
        let source = result
            .groups
            .iter()
            .flat_map(|group| &group.files)
            .find(|hit| hit.source.path.as_str() == path)
            .map(|hit| &hit.source);
        let preview = (|| {
            let source = source.context("source unavailable in the current native Query")?;
            let (host, command) = self.read_context.context("actual native read host")?;
            let service = host
                .services
                .iter()
                .find(|service| service.library_id() == &source.library_id)
                .context("source library is not selected by this Query host")?;
            let permit = service
                .native_scope(&host.session, command, None)
                .map_err(refusal)
                .context("preview native scope")?;
            let native = service
                .source(
                    &permit,
                    &source.path,
                    Budget {
                        max_files: 1,
                        max_bytes: result.applied.budget.max_bytes.get(),
                        max_millis: result.applied.budget.max_millis.get(),
                        max_memory_bytes: 4 * MIB,
                    },
                )
                .context("preview confined original")?;
            if let Some(digest) = &source.digest {
                anyhow::ensure!(
                    digest.as_str() == native.version().as_str(),
                    "preview source version differs from Query"
                );
            }
            // Query pins the original witness, so even an equal-byte replacement refuses before parsing.
            controller
                .search_result()
                .context("preview original witness")?;
            let input = native
                .file()
                .context("preview source before extraction")?
                .try_clone()?;
            let extracted =
                crate::extract::extract_file(&input, native.hint(), crate::MAX_TEXT_BYTES, None)
                    .map_err(|error| crate::admitted::input_error(error, input))?;
            Ok((extracted, native))
        })();
        let (mut extracted, native) = match preview {
            Ok(value) => value,
            Err(error) => {
                if error.is::<crate::admitted::UnsettledProcessing>() {
                    return Err(error);
                }
                let check = |started| controller.check_write(started);
                let mut checked = Checked::new(output, &check);
                serde_json::to_writer(
                    &mut checked,
                    &serde_json::json!({"jsonrpc":"2.0","id":id,"result":{"content":[{"type":"text","text":format!("{error:#}")}],"isError":true}}),
                )?;
                checked.flush()?;
                checked.write_all(b"\n")?;
                checked.output.flush()?;
                return Ok(());
            }
        };
        crate::mcp::limit_read(&mut extracted.value);
        // Borrow the paid extraction and the controller's canonical record; do not clone either.
        #[derive(Serialize)]
        struct Preview<'a> {
            path: &'a str,
            text: &'a str,
            status: &'a str,
            warnings: &'a [String],
            metadata: &'a wire::Source,
        }
        let delivered: Result<()> = (|| {
            native.check().context("preview source after extraction")?;
            let check = |started| controller.check_write(started);
            let mut checked = Checked::new(output, &check);
            checked.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":")?;
            serde_json::to_writer(&mut checked, id)?;
            checked.write_all(b",\"result\":{\"content\":[{\"type\":\"text\",\"text\":\"")?;
            serde_json::to_writer(
                Escaped {
                    output: &mut checked,
                },
                &Preview {
                    path,
                    text: &extracted.value.text,
                    status: &extracted.value.status,
                    warnings: &extracted.value.warnings,
                    metadata: source.expect("source checked before extraction"),
                },
            )?;
            checked.write_all(b"\"}],\"isError\":false}}")?;
            checked.flush()?;
            // LF commits this frame. Flush all source bytes first; after LF only public framing
            // remains, so a client's next edit cannot retrospectively invalidate this response.
            checked.write_all(b"\n")?;
            checked.output.flush()?;
            Ok(())
        })();
        drop(native);
        drop(extracted.value);
        let mut collected = Ok(());
        for mut credit in extracted.retained {
            if let Err(error) = credit.finish() {
                collected = Err(error.into());
            }
        }
        delivered.and(collected).context("preview delivery")
    }
    /// Write the canonical response, rechecking before each controlled chunk and final flush.
    pub fn write_wire(&mut self, output: &mut impl Write) -> Result<()> {
        match &mut self.content {
            ReplyContent::Search {
                controller,
                encoded,
            } => {
                write_admitted(output, encoded, &|started| controller.check_write(started))?;
            }
            ReplyContent::Error {
                cause,
                code,
                method,
            } => {
                let response = query_error_response(self.request_id.clone(), *code, *method, cause);
                serde_json::to_writer(&mut *output, &response)?;
                output.flush()?;
            }
        }
        Ok(())
    }
    /// Write one MCP tool response without cloning result bodies or dropping delivery guards.
    pub fn write_mcp(
        &mut self,
        output: &mut impl Write,
        id: &serde_json::Value,
        legacy: bool,
    ) -> Result<()> {
        let response = match &mut self.content {
            ReplyContent::Search {
                controller,
                encoded,
            } => {
                let delivery = write_checked(output, *controller, |checked| {
                    checked.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":")?;
                    serde_json::to_writer(&mut *checked, id)?;
                    checked.write_all(b",\"result\":{\"content\":[{\"type\":\"text\",\"text\":")?;
                    if legacy {
                        checked.write_all(b"\"")?;
                        let result = controller.search_result()?;
                        serde_json::to_writer(
                            Escaped { output: checked },
                            &LegacyHits {
                                result,
                                libraries: self.libraries,
                            },
                        )?;
                        checked.write_all(b"\"")?;
                    } else {
                        serde_json::to_writer(&mut *checked, std::str::from_utf8(encoded)?)?;
                    }
                    let notice = controller.index_notice()?;
                    if !notice.is_empty() {
                        checked.write_all(b"},{\"type\":\"text\",\"text\":")?;
                        serde_json::to_writer(&mut *checked, notice)?;
                    }
                    checked.write_all(b"}]")?;
                    if !legacy {
                        checked.write_all(b",\"structuredContent\":")?;
                        checked.write_all(encoded)?;
                    }
                    checked.write_all(b",\"isError\":false}}\n")?;
                    Ok(())
                });
                match delivery {
                    Ok(()) => return Ok(()),
                    Err(error) if error.is::<DeliveryFailed>() => return Err(error),
                    Err(error) => {
                        query_error_response(self.request_id.clone(), code(&error), None, &error)
                    }
                }
            }
            ReplyContent::Error {
                cause,
                code,
                method,
            } => query_error_response(self.request_id.clone(), *code, *method, cause),
        };
        serde_json::to_writer(
            &mut *output,
            &serde_json::json!({"jsonrpc":"2.0","id":id,"result":{"content":[{"type":"text","text":serde_json::to_string(&response)?}],"structuredContent":response,"isError":true}}),
        )?;
        output.write_all(b"\n")?;
        output.flush()?;
        Ok(())
    }
    /// Write complete labelled SearchResult data for an explicitly canonical CLI request.
    pub fn write_search(&mut self, output: &mut impl Write) -> Result<()> {
        let ReplyContent::Search { controller, .. } = &mut self.content else {
            return self.write_wire(output);
        };
        let result = controller.search_result()?;
        write_checked(output, *controller, |checked| {
            serde_json::to_writer(checked, result)?;
            Ok(())
        })
    }
    /// Print native per-library hits without sorting incomparable scores across groups.
    pub fn write_text(&mut self, output: &mut impl Write) -> Result<()> {
        let ReplyContent::Search { controller, .. } = &mut self.content else {
            return self.write_wire(output);
        };
        let result = controller.search_result()?;
        write_checked(output, *controller, |checked| {
            for group in &result.groups {
                for hit in &group.files {
                    writeln!(
                        checked,
                        "{}  {}  {}",
                        group.library_id.as_str(),
                        hit.source.path.as_str(),
                        hit.score.map_or(0.0, |score| score.get())
                    )?;
                    if hit.governance == Some(wire::HitGovernance::UngovernedSource) {
                        writeln!(checked, "  ungoverned_source")?;
                    }
                    if let Some(evidence) = hit.evidence.first() {
                        writeln!(checked, "  {}", evidence.snippet)?;
                    }
                }
            }
            Ok(())
        })
    }
    /// Legacy array projection for the original CLI/MCP aliases; groups retain native ordering.
    pub fn write_legacy(&mut self, output: &mut impl Write) -> Result<()> {
        let ReplyContent::Search { controller, .. } = &mut self.content else {
            return self.write_wire(output);
        };
        let result = controller.search_result()?;
        write_checked(output, *controller, |checked| {
            serde_json::to_writer(
                checked,
                &LegacyHits {
                    result,
                    libraries: self.libraries,
                },
            )?;
            Ok(())
        })
    }
    /// Write a successful search's prefix notice to CLI stderr, if present.
    /// Stop on access loss or an output failure, including a failed final flush.
    pub fn write_index_notice(&self, output: &mut impl Write) -> Result<()> {
        if let ReplyContent::Search { controller, .. } = &self.content {
            let notice = controller.index_notice()?;
            if !notice.is_empty() {
                write_checked(output, *controller, |checked| {
                    checked.write_all(notice.as_bytes())?;
                    Ok(())
                })?;
            }
        }
        Ok(())
    }
    /// Return a human-readable notice when any delivered group had partial enumeration.
    /// Rechecks the live delivery guard so non-canonical CLI notices cannot outlive access.
    pub fn partial_notice(&self) -> Result<Option<String>> {
        let ReplyContent::Search { controller, .. } = &self.content else {
            return Ok(None);
        };
        let result = controller.search_result()?;
        let reasons: Vec<&str> = result
            .groups
            .iter()
            .filter(|group| group.coverage.enumeration == wire::Enumeration::Partial)
            .map(|group| {
                group
                    .coverage
                    .stopped_reason
                    .as_deref()
                    .unwrap_or("bounded_search")
            })
            .collect();
        if reasons.is_empty() {
            return Ok(None);
        }
        Ok(Some(format!(
            "notice: search results are incomplete (enumeration=partial, reason={})",
            reasons.join(",")
        )))
    }
}
/// Translate the original single-string aliases without changing whole tag or keyword values.
pub fn legacy_request(
    host: &NativeQueryHost,
    query: &str,
    mode: &str,
    tags: &[String],
    limit: usize,
    case_sensitive: bool,
    image: bool,
) -> Result<wire::Request> {
    foreground_query(
        &host.library_ids(),
        query,
        mode,
        tags,
        limit,
        case_sensitive,
        image,
    )
}

/// Encodes the local CLI Query defaults for the selected library IDs.
fn foreground_query(
    libraries: &[wire::Id],
    query: &str,
    mode: &str,
    tags: &[String],
    limit: usize,
    case_sensitive: bool,
    image: bool,
) -> Result<wire::Request> {
    let methods = match mode {
        "bm25" => vec!["bm25"],
        "literal" => vec!["literal"],
        "regex" | "grep" => vec!["regex"],
        "files" => vec!["files"],
        "tags" => vec!["tags"],
        "semantic" => vec!["semantic"],
        "hybrid" => vec!["bm25", "semantic"],
        _ => bail!("unknown search mode"),
    };
    anyhow::ensure!(
        !image || methods.contains(&"semantic"),
        "image query requires semantic mode"
    );
    let keywords: Vec<_> = if query.is_empty() {
        vec![]
    } else {
        vec![query]
    };
    wire::decode_request(&serde_json::to_vec(&serde_json::json!({"wire_version":1,"request_id":"foreground-query","command":{"op":"query","query":{"library_ids":libraries,"keywords":keywords,"methods":methods,"required_tags":tags,"case_sensitive":case_sensitive,"limit":limit,"image_query":null,"budget":{"max_files":QUERY_MAX_FILES,"max_bytes":QUERY_MAX_BYTES.to_string(),"max_millis":QUERY_MAX_MILLIS,"max_memory_bytes":"536870912"}}}}))?).map_err(Into::into)
}

/// Run a local published-corpus operation under the same selected read authority as Query.
pub fn run_governed(
    kb: &KnowledgeBase,
    operation: GovernedOperation<'_>,
    output: &mut impl Write,
) -> Result<()> {
    // Legacy explicit index assigns the library ID. There can be no selected History yet.
    if matches!(operation, GovernedOperation::Refresh) && kb.config.library_id.is_none() {
        return Ok(());
    }
    if !crate::publication::LocalHistory::governs(kb)? {
        if matches!(operation, GovernedOperation::Refresh) {
            return Ok(());
        }
        if matches!(operation, GovernedOperation::View(_)) {
            return Err(refusal(wire::ErrorCode::Unsupported));
        }
        bail!("no accepted governed publication");
    }
    let host = NativeQueryHost::open(vec![kb.clone()], true)?;
    host.governed_operation(
        host.services[0].library_id(),
        operation,
        &mut |bytes, check| write_admitted(output, bytes, check),
    )
}

/// Check authorization before each actual write, including short or interrupted retries, and flush.
/// Stop on revocation, zero progress or any other output failure.
pub(crate) fn write_admitted(
    output: &mut impl Write,
    bytes: &[u8],
    check: &dyn Fn(bool) -> Result<()>,
) -> Result<()> {
    let mut checked = Checked::new(output, check);
    let result = checked.write_all(bytes).and_then(|()| checked.flush());
    checked.finish(result.map_err(Into::into))
}

/// Projects a fixed data-budget reason into either local Query response.
fn query_error_response(
    request_id: wire::Id,
    code: wire::ErrorCode,
    method: Option<wire::SearchMethod>,
    cause: &anyhow::Error,
) -> wire::Response {
    let mut response = error_response(request_id, code, method);
    if let wire::Result::Error { error } = &mut response.result
        && let Some(message) = NativeTupleQuery::data_budget_message(cause)
    {
        error.message = message.into();
    }
    response
}

/// Fixed public error metadata; original owning failures remain with the synchronous reply.
pub fn error_response(
    request_id: wire::Id,
    code: wire::ErrorCode,
    method: Option<wire::SearchMethod>,
) -> wire::Response {
    wire::Response {
        wire_version: 1,
        request_id,
        result: wire::Result::Error {
            error: wire::ServiceError {
                code,
                message: match code {
                    wire::ErrorCode::Busy => "Native query is waiting for resources",
                    wire::ErrorCode::Changed => "The query input changed meanwhile. Ask again.",
                    _ => "Native query refused",
                }
                .into(),
                retryable: code == wire::ErrorCode::Busy,
                operation_id: None,
                library_id: None,
                source_id: None,
                job_id: None,
                method,
                recovery_paths: vec![],
            },
        },
    }
}
/// Buffers serializer fragments above the live delivery checks within the prepaid transport window.
fn write_checked<W: Write>(
    output: &mut W,
    controller: &dyn SearchDelivery,
    encode: impl FnOnce(&mut io::BufWriter<Checked<'_, W>>) -> Result<()>,
) -> Result<()> {
    let check = |started| controller.check_write(started);
    let mut staged = io::BufWriter::with_capacity(16 * 1024, Checked::new(output, &check));
    let result = encode(&mut staged).and_then(|()| staged.flush().map_err(Into::into));
    // Drop any undelivered bytes after an error without an implicit second delivery attempt.
    let (checked, _) = staged.into_parts();
    checked.finish(result)
}

/// A transport error or an incomplete frame cannot be followed by a refusal frame.
#[derive(Debug)]
pub(crate) struct DeliveryFailed;
impl std::fmt::Display for DeliveryFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("native output delivery failed")
    }
}

/// Check the current owner at the real destination, not at a serializer's staging buffer.
struct Checked<'a, W> {
    output: &'a mut W,
    check: &'a dyn Fn(bool) -> Result<()>,
    started: bool,
    refusal: Option<anyhow::Error>,
}
impl<'a, W> Checked<'a, W> {
    /// Start with no bytes delivered. The owner checks each actual attempt and flush.
    fn new(output: &'a mut W, check: &'a dyn Fn(bool) -> Result<()>) -> Self {
        Self {
            output,
            check,
            started: false,
            refusal: None,
        }
    }

    /// Retain a typed pre-output refusal across IO and serializer error conversions.
    fn admit(&mut self) -> io::Result<()> {
        (self.check)(self.started).map_err(|error| {
            if self.started {
                return io::Error::other(error);
            }
            self.refusal = Some(error);
            io::Error::other("native output refused before delivery")
        })
    }

    /// Only an actual owner refusal before any progress can replace the intended frame.
    fn finish(self, result: Result<()>) -> Result<()> {
        match self.refusal {
            Some(error) => Err(error),
            None => result.context(DeliveryFailed),
        }
    }
}
impl<W: Write> Write for Checked<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.admit()?;
        let written = self.output.write(&bytes[..bytes.len().min(16 * 1024)])?;
        self.started |= written > 0;
        Ok(written)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.admit()?;
        self.output.flush()
    }
}
struct Escaped<'a, W> {
    output: &'a mut W,
}
impl<W: Write> Write for Escaped<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut start = 0;
        for (i, b) in bytes.iter().copied().enumerate() {
            let escape = match b {
                b'"' => Some(b"\\\"".as_slice()),
                b'\\' => Some(b"\\\\".as_slice()),
                b'\n' => Some(b"\\n".as_slice()),
                b'\r' => Some(b"\\r".as_slice()),
                b'\t' => Some(b"\\t".as_slice()),
                _ => None,
            };
            if let Some(escape) = escape {
                self.output.write_all(&bytes[start..i])?;
                self.output.write_all(escape)?;
                start = i + 1;
            } else if b < 0x20 {
                self.output.write_all(&bytes[start..i])?;
                let hex = b"0123456789abcdef";
                self.output.write_all(&[
                    b'\\',
                    b'u',
                    b'0',
                    b'0',
                    hex[(b >> 4) as usize],
                    hex[(b & 15) as usize],
                ])?;
                start = i + 1;
            }
        }
        self.output.write_all(&bytes[start..])?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.output.flush()
    }
}
struct LegacyHits<'a> {
    result: &'a wire::SearchResult,
    libraries: &'a [KnowledgeBase],
}
impl Serialize for LegacyHits<'_> {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;
        let mut seq = serializer.serialize_seq(None)?;
        for group in &self.result.groups {
            let root = self
                .libraries
                .iter()
                .find(|kb| kb.config.library_id.as_deref() == Some(group.library_id.as_str()))
                .map(|kb| &kb.root);
            for hit in &group.files {
                let evidence = hit.evidence.first();
                let (line, start_seconds, end_seconds) = match evidence.map(|e| &e.locator) {
                    Some(
                        wire::Locator::OriginalLines { start_line, .. }
                        | wire::Locator::RepresentationLines { start_line, .. },
                    ) => (Some(start_line.get()), None, None),
                    Some(wire::Locator::Page { start_line, .. }) => {
                        (start_line.map(|line| line.get()), None, None)
                    }
                    Some(wire::Locator::Time {
                        start_ms, end_ms, ..
                    }) => (
                        None,
                        Some(start_ms.get() as f64 / 1000.0),
                        Some(end_ms.get() as f64 / 1000.0),
                    ),
                    _ => (None, None, None),
                };
                let mode = if self.result.applied.methods.len() > 1 {
                    "hybrid"
                } else {
                    match self.result.applied.methods[0] {
                        wire::SearchMethod::Bm25 => "bm25",
                        wire::SearchMethod::Literal => "literal",
                        wire::SearchMethod::Regex => "grep",
                        wire::SearchMethod::Files => "files",
                        wire::SearchMethod::Tags => "tags",
                        wire::SearchMethod::Semantic => "semantic",
                    }
                };
                seq.serialize_element(&LegacyHit {
                    root: root.map(|root| root.as_path()),
                    path: hit.source.path.as_str(),
                    governance: hit.governance,
                    title: &hit.source.title,
                    tags: &hit.source.tags,
                    score: hit.score.map_or(0.0, |score| score.get()),
                    snippet: evidence.map(|e| e.snippet.as_str()).unwrap_or(""),
                    mode,
                    line,
                    start_seconds,
                    end_seconds,
                })?;
            }
        }
        seq.end()
    }
}

#[derive(Serialize)]
struct LegacyHit<'a> {
    root: Option<&'a std::path::Path>,
    path: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    governance: Option<wire::HitGovernance>,
    title: &'a str,
    tags: &'a [String],
    score: f64,
    snippet: &'a str,
    mode: &'a str,
    line: Option<u64>,
    start_seconds: Option<f64>,
    end_seconds: Option<f64>,
}

struct CommandWrite<'a, W> {
    output: &'a mut W,
    deliveries: &'a [wire::runtime::Delivery],
}
impl<W: Write> Write for CommandWrite<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        for delivery in self.deliveries {
            delivery
                .check()
                .map_err(|code| io::Error::other(format!("native delivery {code:?}")))?;
        }
        self.output.write(&bytes[..bytes.len().min(16 * 1024)])
    }
    fn flush(&mut self) -> io::Result<()> {
        for delivery in self.deliveries {
            delivery
                .check()
                .map_err(|code| io::Error::other(format!("native delivery {code:?}")))?;
        }
        self.output.flush()
    }
}

// Routing DATA from the frozen command. The chosen runtime still performs actual scope admission.
fn command_library(command: &wire::Command) -> Option<&wire::Id> {
    use wire::Command::*;
    match command {
        LibraryStatus { library_id }
        | MountAttach { library_id, .. }
        | MountDetach { library_id, .. }
        | MountList { library_id }
        | Browse { library_id, .. }
        | Hydrate { library_id, .. }
        | Refresh { library_id, .. }
        | Pin { library_id, .. }
        | Process { library_id, .. }
        | HistoryList { library_id, .. }
        | HistoryDiff { library_id, .. }
        | ProposalList { library_id }
        | ProposalDiff { library_id, .. }
        | ConfirmMerge { library_id, .. }
        | Sync { library_id, .. }
        | SyncSchedule { library_id, .. }
        | EpubPlan { library_id, .. }
        | EpubExport { library_id, .. }
        | SnapshotPlan { library_id, .. }
        | SnapshotCreate { library_id, .. }
        | MigrationPlan { library_id }
        | MigrationApply { library_id, .. }
        | V1ExportPlan { library_id, .. }
        | ExposureGet { library_id }
        | ExposureSet { library_id, .. }
        | ImportFile { library_id, .. } => Some(library_id),
        SourceDetails { source }
        | VerifySource { source, .. }
        | ReadRange { source, .. }
        | ReadRepresentation { source, .. }
        | Annotate { source, .. }
        | Trash { source, .. }
        | Transfer { source, .. } => Some(&source.library_id),
        EditText { target, .. } => Some(&target.library_id),
        OperationStatus { library_id, .. } => library_id.as_ref(),
        _ => None,
    }
}
