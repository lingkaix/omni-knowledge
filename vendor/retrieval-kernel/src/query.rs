//! Scope-local BM25 and complete scans of admitted canonical representations.
use crate::model::*;
use crate::store::*;
use crate::text::*;
use grep_matcher::Matcher;
use grep_regex::{RegexMatcher, RegexMatcherBuilder};
use grep_searcher::{Searcher, SearcherBuilder, Sink, SinkMatch};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use tantivy::collector::TopDocs;
use tantivy::query::{
    BooleanQuery, BoostQuery, EnableScoring, Occur, Query as TantivyQuery, TermQuery,
};
use tantivy::schema::{IndexRecordOption, Value};
use tantivy::{DocAddress, DocSet, Index, Searcher as IndexSearcher, TantivyDocument, Term};

impl Kernel {
    /// Search only caller-named scopes. No global inventory or authorization state is consulted.
    pub fn search(&self, query: Query) -> Result<SearchResult> {
        self.search_inner(query, &Budget::new())
    }
    /// Search under a caller-shared cancellation state and monotonic deadline.
    pub fn search_controlled(&self, query: Query, control: &Control) -> Result<SearchResult> {
        control.check()?;
        self.search_inner(query, &Budget::controlled(control))
    }
    /// Run a query under its request-local cancellation and wall budget.
    pub(crate) fn search_inner(&self, query: Query, budget: &Budget) -> Result<SearchResult> {
        QueryContext::Native(self).search_inner(query, budget)
    }
}

/// One query implementation for ordinary native and held generic generations.
enum QueryContext<'a> {
    Native(&'a Kernel),
    Provided(&'a crate::directory::SourceGeneration),
}
/// Enter the same mature query implementation without fabricating a filesystem kernel.
pub(crate) fn search_generation(
    generation: &crate::directory::SourceGeneration,
    query: Query,
    budget: &Budget,
) -> Result<SearchResult> {
    QueryContext::Provided(generation).search_inner(query, budget)
}
/// Read/seek contract shared by native files and actual held source ranges.
trait ReadSeek: Read + Seek {}
impl<T: Read + Seek> ReadSeek for T {}
impl QueryContext<'_> {
    /// Pin exactly the selected generation, never a different latest pointer.
    fn pin(&self, scope: &str) -> Result<Pin> {
        match self {
            Self::Native(kernel) => kernel.pin(scope),
            Self::Provided(generation) if scope == generation.manifest.scope => {
                generation.components.check()?;
                generation.originals.check()?;
                Ok(Pin::provided((*generation).clone()))
            }
            Self::Provided(_) => Err(error("unavailable", "selected generation scope mismatch")),
        }
    }
    /// Only the native mutable store can retire unpinned generations.
    fn collect(&self, scope: &str) -> Result<()> {
        match self {
            Self::Native(kernel) => kernel.collect(scope),
            Self::Provided(_) => Ok(()),
        }
    }
    /// Execute the unchanged kernel eligibility, analyzer, scanner and ranking pipeline.
    fn search_inner(&self, query: Query, budget: &Budget) -> Result<SearchResult> {
        let regex = validate_query(&query)?;
        let mut result = SearchResult {
            generations: BTreeMap::new(),
            mode: query.mode,
            hits: vec![],
            coverage: Coverage {
                inventory_complete: true,
                representations_complete: true,
                matches_complete: true,
                ..Coverage::default()
            },
            complete: false,
        };
        let mut scan_occurrences = 0;
        let mut pins = Vec::new();
        for view in &query.scopes {
            if let Err(e) = budget.check() {
                result.coverage.inventory_complete = false;
                result.coverage.representations_complete = false;
                result.coverage.stopped_work += 1;
                reason(&mut result.coverage, &e.code);
                break;
            }
            // Only this exact scope is opened. Statistics belong to its independent generation.
            let pin = self.pin(&view.scope)?;
            result
                .generations
                .insert(view.scope.clone(), pin.id.clone());
            result.coverage.admitted_objects += view.documents.len() + view.unavailable_objects;
            let unavailable = view.unavailable_objects;
            if unavailable > 0 {
                result.coverage.inventory_complete = false;
                result.coverage.stopped_work += unavailable;
                *result
                    .coverage
                    .reasons
                    .entry("source-unavailable".into())
                    .or_default() += unavailable;
            }
            let live: BTreeMap<_, _> = view.documents.iter().map(|d| (&d.key, d)).collect();
            let indexed: BTreeSet<_> = pin
                .manifest
                .documents
                .iter()
                .map(|r| &r.document.key)
                .collect();
            result.coverage.stale_revisions +=
                live.keys().filter(|k| !indexed.contains(**k)).count();
            let mut usable = BTreeSet::new();
            for (number, record) in pin.manifest.documents.iter().enumerate() {
                // Omitted/ineligible is not a stale admitted revision or public count.
                let Some(current) = live.get(&record.document.key) else {
                    continue;
                };
                if current.identity() != record.document {
                    result.coverage.stale_revisions += 1;
                    continue;
                }
                if matches!(record.document.content, Content::Unreadable) {
                    result.coverage.unsupported_bodies += 1;
                }
                if matches!(
                    record.document.content,
                    Content::Representation {
                        complete: false,
                        ..
                    }
                ) {
                    result.coverage.representations_complete = false;
                    reason(&mut result.coverage, "partial");
                }
                if !matches!(
                    record.status,
                    TextStatus::TextExtracted | TextStatus::Unsupported
                ) {
                    result.coverage.stopped_work += 1;
                    result.coverage.representations_complete = false;
                    reason(&mut result.coverage, status_reason(record.status));
                    // Partial indexed chunks can be returned only after full current identity verification.
                    if !matches!(
                        record.status,
                        TextStatus::Partial | TextStatus::ResourceLimited
                    ) {
                        continue;
                    }
                }
                let verified = (|| {
                    budget.check()?;
                    if query.mode == Mode::Lexical {
                        self.check_source_stamp(record)
                    } else {
                        self.verify(&pin, record, current, budget)
                    }
                })();
                match verified {
                    Ok(()) => {
                        usable.insert(number);
                        result.coverage.searched_representations += 1;
                    }
                    Err(e) => incomplete_representation(&mut result.coverage, &e.code),
                }
            }
            if query.mode == Mode::Lexical {
                if let Err(e) = lexical(self, &pin, &query, &usable, &live, &mut result, budget) {
                    if ![
                        "partial",
                        "resource-limited",
                        "unavailable",
                        "failed",
                        "stale",
                        "io",
                    ]
                    .contains(&e.code.as_str())
                    {
                        return Err(e);
                    }
                    result.coverage.representations_complete = false;
                    result.coverage.stopped_work += 1;
                    reason(&mut result.coverage, &e.code);
                }
            } else {
                for number in usable {
                    let record = &pin.manifest.documents[number];
                    let mut local = vec![];
                    let mut occurrences = 0;
                    let scan = (|| -> Result<()> {
                        let mut file =
                            self.representation(&pin, record, live[&record.document.key])?;
                        for (unit_id, unit) in record.units.iter().enumerate() {
                            budget.check()?;
                            if !budget.scan_field(unit.field.as_deref()) {
                                continue;
                            }
                            file.seek(SeekFrom::Start(unit.start)).map_err(io_error)?;
                            let mut emit = |start: u64, end: u64, preview: &str| {
                                occurrences += 1;
                                if local.len() < query.limit {
                                    local.push(hit(
                                        &pin,
                                        record,
                                        unit_id,
                                        start..end,
                                        0,
                                        None,
                                        bounded_preview(preview),
                                    ));
                                }
                            };
                            match query.mode {
                                Mode::Exact => literal(
                                    (&mut file).take(unit.end - unit.start),
                                    query.query.as_bytes(),
                                    unit.start,
                                    budget,
                                    &mut emit,
                                )?,
                                Mode::Regex => regex_lines(
                                    (&mut file).take(unit.end - unit.start),
                                    regex.as_ref().unwrap(),
                                    unit.start,
                                    budget,
                                    &mut emit,
                                )?,
                                Mode::Lexical => unreachable!(),
                            }
                        }
                        Ok(())
                    })();
                    // A scan stop does not invalidate evidence verified before the scan.
                    // Repeat identity verification while the request budget permits; a detected
                    // revision change or malformed current text discards hits. Other failures stay incomplete.
                    let verification = match budget.check() {
                        Ok(()) => self.verify(&pin, record, live[&record.document.key], budget),
                        Err(e) => Err(e),
                    };
                    if !verification
                        .as_ref()
                        .is_err_and(|e| e.code == "stale" || e.code == "failed")
                    {
                        if occurrences > 0 {
                            result.coverage.matching_documents += 1;
                        }
                        scan_occurrences += occurrences;
                        result.hits.extend(local);
                        result.hits.sort_by(scan_order);
                        result.hits.truncate(query.limit);
                    }
                    let outcome = match verification {
                        Err(e) if e.code != "partial" && e.code != "resource-limited" => Err(e),
                        verification => scan.and(verification),
                    };
                    match outcome {
                        Ok(()) => {}
                        Err(e) => {
                            incomplete_representation(&mut result.coverage, &e.code);
                        }
                    }
                }
            }
            if query.mode == Mode::Lexical {
                result.hits.sort_by(|a, b| {
                    b.score
                        .unwrap()
                        .total_cmp(&a.score.unwrap())
                        .then(a.key.cmp(&b.key))
                        .then(a.chunk.cmp(&b.chunk))
                        .then(a.scope.cmp(&b.scope))
                });
                result.hits.truncate(query.limit);
            }
            pins.push(pin);
        }
        result.coverage.inventory_complete &= result.coverage.stale_revisions == 0;
        if result.coverage.stale_revisions > 0 {
            reason(&mut result.coverage, "stale");
        }
        if query.mode == Mode::Lexical {
            result.hits.sort_by(|a, b| {
                b.score
                    .unwrap()
                    .total_cmp(&a.score.unwrap())
                    .then(a.key.cmp(&b.key))
                    .then(a.chunk.cmp(&b.chunk))
                    .then(a.scope.cmp(&b.scope))
            });
            result.hits.truncate(query.limit);
        } else {
            result.hits.sort_by(scan_order);
            result.coverage.omitted_matches = scan_occurrences - result.hits.len();
            result.coverage.matches_complete = result.coverage.omitted_matches == 0
                && result.coverage.inventory_complete
                && result.coverage.representations_complete;
        }
        // Keep transport output bounded before serialization can allocate an oversized response.
        let mut output_bytes = 0;
        let mut retained = 0;
        for candidate in &result.hits {
            let bytes = serde_json::to_vec(candidate).map_err(io_error)?.len();
            if output_bytes + bytes > FRAME_BYTES / 2 {
                break;
            }
            output_bytes += bytes;
            retained += 1;
        }
        if retained < result.hits.len() {
            result.coverage.omitted_matches += result.hits.len() - retained;
            result.hits.truncate(retained);
            result.coverage.matches_complete = false;
            reason(&mut result.coverage, "output-limit");
        }
        result.coverage.enumeration_complete = query.mode == Mode::Lexical
            && result.coverage.inventory_complete
            && result.coverage.representations_complete
            && result.coverage.matching_documents == result.hits.len();
        result.complete = result.coverage.inventory_complete
            && result.coverage.representations_complete
            && result.coverage.matches_complete;
        drop(pins);
        for scope in result.generations.keys() {
            self.collect(scope)?;
        }
        Ok(result)
    }
    /// Check mutable native paths using metadata. Held directories supply their own currentness guard.
    fn check_source_stamp(&self, record: &Record) -> Result<()> {
        match self {
            Self::Native(kernel) => kernel.check_source_stamp(record),
            Self::Provided(_) => Ok(()),
        }
    }
    /// Open direct canonical text or the exact immutable sidecar bound by this reader pin.
    fn representation(
        &self,
        pin: &Pin,
        record: &Record,
        current: &Document,
    ) -> Result<Box<dyn ReadSeek>> {
        if let Some(provider) = &pin.provider {
            provider.components.check()?;
            provider.originals.check()?;
            let (directory, name, range) = if let Some(sidecar) = &record.sidecar {
                (&provider.components, sidecar.as_str(), None)
            } else {
                match &record.document.content {
                    Content::Text { path, range } => {
                        (&provider.originals, path.as_str(), range.as_ref())
                    }
                    Content::Representation { path, .. } => {
                        (&provider.originals, path.as_str(), None)
                    }
                    Content::InlineText { .. } => {
                        return Ok(Box::new(match &current.content {
                            Content::InlineText { text } => TextFile::inline(text)?,
                            _ => return Err(error("stale", "canonical text handle changed")),
                        }));
                    }
                    _ => return Err(error("unavailable", "canonical source unavailable")),
                }
            };
            return Ok(Box::new(crate::directory::RangeReader::new(
                directory.open(name)?,
                range,
            )?));
        }
        let Self::Native(kernel) = self else {
            return Err(error("unavailable", "generation provider missing"));
        };
        let file = match &record.document.content {
            Content::Text { path, range } => {
                TextFile::new(open_source(&kernel.source, path)?, range.as_ref())
            }
            Content::Representation { path, .. } => {
                TextFile::new(open_source(&kernel.source, path)?, None)
            }
            Content::InlineText { .. } => match &current.content {
                Content::InlineText { text } => TextFile::inline(text),
                _ => Err(error("stale", "canonical text handle changed")),
            },
            Content::Unreadable => {
                use std::os::unix::fs::OpenOptionsExt;
                let path = record
                    .sidecar
                    .as_ref()
                    .ok_or_else(|| error("unavailable", "committed sidecar unavailable"))?;
                if !path.starts_with("sidecars/") || path.contains("..") {
                    return Err(error("unavailable", "committed sidecar identity invalid"));
                }
                let file = std::fs::OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_NOFOLLOW)
                    .open(pin.path.join(path))
                    .map_err(io_error)?;
                TextFile::new(file, None)
            }
            Content::Unavailable => Err(error("unavailable", "canonical source unavailable")),
        }?;
        Ok(Box::new(file))
    }
    /// Verify the pinned representation before admitting any hit, then repeat after scans.
    fn verify(
        &self,
        pin: &Pin,
        record: &Record,
        current: &Document,
        budget: &Budget,
    ) -> Result<()> {
        self.check_source_stamp(record)?;
        let mut file = self.representation(pin, record, current)?;
        let (hash, size) = if record.sidecar.is_some() {
            digest_reader(&mut file, budget)?
        } else {
            let (hash, size, _) = inspect(&mut file, budget)?;
            (hash, size)
        };
        let expected_size = match &record.document.content {
            Content::Representation { size, .. } => *size,
            _ => record.document.size,
        };
        if hash != record.representation_digest
            || (record.sidecar.is_none() && size != expected_size)
        {
            return Err(error("stale", "representation changed since publication"));
        }
        if record.sidecar.is_some() && size > SIDECAR_BYTES as u64 {
            return Err(error("unavailable", "committed sidecar exceeds budget"));
        }
        self.check_source_stamp(record)
    }
}
/// Validate every request field and regex before opening a generation or canonical text.
pub(crate) fn validate_query(query: &Query) -> Result<Option<RegexMatcher>> {
    if query.query.is_empty()
        || query.query.len() > QUERY_BYTES
        || query.limit == 0
        || query.limit > RESULT_LIMIT
        || query.scopes.len() > 128
    {
        return Err(error(
            "invalid-request",
            "query or result limit exceeds bounds",
        ));
    }
    let mut scopes = BTreeSet::new();
    for view in &query.scopes {
        validate_view(view, true)?;
        if !scopes.insert(&view.scope) {
            return Err(error("invalid-request", "duplicate readable scope"));
        }
    }
    if query.mode != Mode::Regex {
        return Ok(None);
    }
    let ast = regex_syntax::ast::parse::Parser::new()
        .parse(&query.query)
        .map_err(|_| error("invalid-request", "unsupported or invalid Rust regex"))?;
    regex_syntax::ast::visit(&ast, RejectLf).map_err(|_| {
        error(
            "invalid-request",
            "explicit LF regex literals are unsupported",
        )
    })?;
    let hir = regex_syntax::Parser::new()
        .parse(&query.query)
        .map_err(|_| error("invalid-request", "unsupported or invalid Rust regex"))?;
    if hir.properties().minimum_len().is_none_or(|n| n == 0) {
        return Err(error(
            "invalid-request",
            "zero-length regex matches are unsupported",
        ));
    }
    let matcher = RegexMatcherBuilder::new()
        .line_terminator(Some(b'\n'))
        .size_limit(1024 * 1024)
        .dfa_size_limit(1024 * 1024)
        .build(&query.query)
        .map_err(|_| {
            error(
                "invalid-request",
                "regex exceeds bounds or contains unsupported LF",
            )
        })?;
    Ok(Some(matcher))
}
/// SAME Tantivy statistics over admitted native chunks; no second scorer/index/tokenizer.
/// Masks are one bounded scope's metadata (existing FRAME_BYTES), never a corpus-wide table.
struct EligibleStatistics<'a> {
    searcher: &'a tantivy::Searcher,
    masks: Vec<Vec<bool>>,
    documents: u64,
    tokens: std::cell::RefCell<BTreeMap<tantivy::schema::Field, u64>>,
    budget: &'a Budget,
}
impl<'a> EligibleStatistics<'a> {
    fn new(
        searcher: &'a tantivy::Searcher,
        field: tantivy::schema::Field,
        usable: &BTreeSet<usize>,
        source_count: usize,
        budget: &'a Budget,
    ) -> Result<Self> {
        let mut masks = Vec::new();
        let mut documents = 0;
        let mut mask_bytes = 0usize;
        let schema = searcher.schema();
        let name = schema.get_field_name(field);
        for segment in searcher.segment_readers() {
            budget.check()?;
            let column = segment.fast_fields().u64(name).map_err(io_error)?;
            let mut mask = Vec::new();
            for doc in 0..segment.max_doc() {
                budget.check()?;
                let number = column
                    .first(doc)
                    .ok_or_else(|| error("unavailable", "native chunk has no source identity"))?;
                let number = usize::try_from(number).map_err(io_error)?;
                if number >= source_count {
                    return Err(error(
                        "unavailable",
                        "native chunk source identity exceeds committed inventory",
                    ));
                }
                mask_bytes = mask_bytes.checked_add(1).ok_or_else(|| {
                    error("resource-limited", "scope eligibility metadata overflow")
                })?;
                if mask_bytes > FRAME_BYTES {
                    return Err(error(
                        "resource-limited",
                        "scope eligibility metadata exceeds existing frame budget",
                    ));
                }
                let keep = !segment.is_deleted(doc) && usable.contains(&number);
                documents += u64::from(keep);
                mask.push(keep);
            }
            masks.push(mask);
        }
        Ok(Self {
            searcher,
            masks,
            documents,
            tokens: std::cell::RefCell::new(BTreeMap::new()),
            budget,
        })
    }
    fn check(&self) -> tantivy::Result<()> {
        self.budget.check().map_err(|_| {
            tantivy::TantivyError::InvalidArgument("admitted statistics stopped".into())
        })
    }
    fn count(
        &self,
        mut postings: tantivy::postings::SegmentPostings,
        mask: &[bool],
        frequencies: bool,
    ) -> tantivy::Result<u64> {
        use tantivy::DocSet;
        use tantivy::postings::Postings;
        let mut count = 0u64;
        let mut checked = 0u8;
        while postings.doc() != tantivy::TERMINATED {
            if checked == 0 {
                self.check()?;
            }
            checked = (checked + 1) % 16;
            if mask.get(postings.doc() as usize).copied().unwrap_or(false) {
                let n = if frequencies {
                    u64::from(postings.term_freq())
                } else {
                    1
                };
                count = count.checked_add(n).ok_or_else(|| {
                    tantivy::TantivyError::InvalidArgument("admitted statistics overflow".into())
                })?;
            }
            postings.advance();
        }
        self.check()?;
        Ok(count)
    }
}
impl tantivy::query::Bm25StatisticsProvider for EligibleStatistics<'_> {
    fn total_num_docs(&self) -> tantivy::Result<u64> {
        self.check()?;
        Ok(self.documents)
    }
    fn total_num_tokens(&self, field: tantivy::schema::Field) -> tantivy::Result<u64> {
        self.check()?;
        if let Some(n) = self.tokens.borrow().get(&field) {
            return Ok(*n);
        }
        let mut total = 0u64;
        for (segment, mask) in self.searcher.segment_readers().iter().zip(&self.masks) {
            let index = segment.inverted_index(field)?;
            let mut terms = index.terms().stream()?;
            while terms.advance() {
                self.check()?;
                let postings = index
                    .read_postings_from_terminfo(terms.value(), IndexRecordOption::WithFreqs)?;
                let n = self.count(postings, mask, true)?;
                total = total.checked_add(n).ok_or_else(|| {
                    tantivy::TantivyError::InvalidArgument("admitted token totals overflow".into())
                })?;
            }
        }
        self.tokens.borrow_mut().insert(field, total);
        self.check()?;
        Ok(total)
    }
    fn doc_freq(&self, term: &Term) -> tantivy::Result<u64> {
        self.check()?;
        let mut total = 0u64;
        for (segment, mask) in self.searcher.segment_readers().iter().zip(&self.masks) {
            if let Some(postings) = segment
                .inverted_index(term.field())?
                .read_postings(term, IndexRecordOption::Basic)?
            {
                total = total
                    .checked_add(self.count(postings, mask, false)?)
                    .ok_or_else(|| {
                        tantivy::TantivyError::InvalidArgument(
                            "admitted document frequency overflow".into(),
                        )
                    })?;
            }
        }
        self.check()?;
        Ok(total)
    }
}

/// Mark distinct admitted source ordinals using postings without scoring or reading source bodies.
fn count_lexical_matches(
    searcher: &IndexSearcher,
    query: &dyn TantivyQuery,
    source_field: &str,
    matched: &mut [Option<bool>],
    budget: &Budget,
    confirm: impl Fn(usize, DocAddress) -> Result<bool>,
) -> Result<()> {
    let weight = query
        .weight(EnableScoring::disabled_from_searcher(searcher))
        .map_err(io_error)?;
    for (ordinal, segment) in searcher.segment_readers().iter().enumerate() {
        budget.check()?;
        let source = segment.fast_fields().u64(source_field).map_err(io_error)?;
        let mut hits = weight.scorer(segment, 1.0).map_err(io_error)?;
        while hits.doc() != tantivy::TERMINATED {
            budget.check()?;
            let doc = hits.doc();
            if !segment.is_deleted(doc) {
                let number = source.first(doc).ok_or_else(|| {
                    error("unavailable", "committed chunk has no source identity")
                })?;
                let number = usize::try_from(number).map_err(io_error)?;
                let entry = matched.get_mut(number).ok_or_else(|| {
                    error("unavailable", "committed inventory disagrees with postings")
                })?;
                if *entry == Some(false) && confirm(number, DocAddress::new(ordinal as u32, doc))? {
                    *entry = Some(true);
                }
            }
            hits.advance();
        }
    }
    Ok(())
}

/// Gram queries only contain CJK characters. The stored runs retain all gaps between them.
fn gram_match(
    term: &str,
    title: bool,
    record: &Record,
    wanted: &[String],
    chunk: &TantivyDocument,
    cjk_literal: tantivy::schema::Field,
) -> bool {
    wanted.iter().any(|token| token == term)
        && if title {
            record.document.title.contains(term)
        } else {
            chunk
                .get_first(cjk_literal)
                .and_then(|value| value.as_str())
                .is_some_and(|literal| literal.contains(term))
        }
}

/// Build an ordinary any-term query; source language fields use their own matching analyzer.
fn lexical(
    kernel: &QueryContext<'_>,
    pin: &Pin,
    query: &Query,
    usable: &BTreeSet<usize>,
    live: &BTreeMap<&SourceKey, &Document>,
    result: &mut SearchResult,
    budget: &Budget,
) -> Result<()> {
    if usable.is_empty() {
        return Ok(());
    }
    let index = match &pin.provider {
        Some(provider) => Index::open(crate::directory::IndexDirectory(
            provider.components.clone(),
        )),
        None => Index::open_in_dir(pin.path.join("index")),
    }
    .map_err(|_| {
        error(
            "unavailable",
            "committed lexical index unavailable; rebuild scope",
        )
    })?;
    #[cfg(test)]
    crate::tests::access("statistics", &pin.manifest.scope);
    if !index.validate_checksum().map_err(io_error)?.is_empty() {
        return Err(error(
            "unavailable",
            "committed lexical checksum failed; rebuild scope",
        ));
    }
    if index.load_metas().map_err(io_error)?.payload.as_deref() != Some(pin.id.as_str()) {
        return Err(error(
            "unavailable",
            "index postings disagree with the committed generation",
        ));
    }
    register(&index)?;
    let (expected_schema, fields) = schema();
    if index.schema() != expected_schema {
        return Err(error(
            "unavailable",
            "committed schema mismatch; rebuild scope",
        ));
    }
    let mut clauses: Vec<(Occur, Box<dyn TantivyQuery>)> = vec![];
    let mut literal_terms = BTreeSet::new();
    let mut language_terms = BTreeMap::new();
    let languages: BTreeSet<_> = pin
        .manifest
        .documents
        .iter()
        .enumerate()
        .filter(|(number, _)| usable.contains(number))
        .map(|(_, r)| r.language.as_str())
        .collect();
    for language in languages {
        let (body, title) = fields.language(language);
        let wanted = tokens(language, &query.query)?;
        for term in &wanted {
            clauses.push((
                Occur::Should,
                Box::new(TermQuery::new(
                    Term::from_field_text(body, term),
                    IndexRecordOption::WithFreqs,
                )),
            ));
            clauses.push((
                Occur::Should,
                Box::new(BoostQuery::new(
                    Box::new(TermQuery::new(
                        Term::from_field_text(title, term),
                        IndexRecordOption::WithFreqs,
                    )),
                    2.0,
                )),
            ));
            if !term.is_empty() && term.chars().all(is_cjk) {
                literal_terms.insert(term.clone());
            }
        }
        language_terms.insert(language, wanted);
    }
    let mut queries: Vec<ScoredQuery<'_>> = vec![(None, Box::new(BooleanQuery::new(clauses)))];
    // Gram postings nominate candidates only. The stored CJK runs retain literal adjacency.
    for term in &literal_terms {
        let chars: Vec<_> = term.chars().collect();
        let width = chars.len().min(3);
        for (field, title, boost) in [(fields.grams, false, 0.1), (fields.title_grams, true, 0.2)] {
            let grams: Vec<(Occur, Box<dyn TantivyQuery>)> = chars
                .windows(width)
                .map(|w| {
                    (
                        Occur::Must,
                        Box::new(TermQuery::new(
                            Term::from_field_text(field, &w.iter().collect::<String>()),
                            IndexRecordOption::WithFreqs,
                        )) as Box<dyn TantivyQuery>,
                    )
                })
                .collect();
            queries.push((
                Some((term, title)),
                Box::new(BoostQuery::new(Box::new(BooleanQuery::new(grams)), boost)),
            ));
        }
    }
    let reader = index
        .reader_builder()
        .reload_policy(tantivy::ReloadPolicy::Manual)
        .try_into()
        .map_err(io_error)?;
    let searcher = reader.searcher();
    let statistics = if usable.len() < pin.manifest.documents.len() {
        Some(EligibleStatistics::new(
            &searcher,
            fields.document,
            usable,
            pin.manifest.documents.len(),
            budget,
        )?)
    } else {
        None
    };
    let count = usize::try_from(
        statistics
            .as_ref()
            .map_or_else(|| searcher.num_docs(), |stats| stats.documents),
    )
    .map_err(io_error)?;
    if count == 0 {
        return Ok(());
    }
    let limit = query.limit.min(count);
    let mut matched: Vec<_> = (0..pin.manifest.documents.len())
        .map(|number| usable.contains(&number).then_some(false))
        .collect();
    let mut best: BTreeMap<usize, Hit> = BTreeMap::new();
    for (literal_term, search_query) in queries {
        budget.check()?;
        count_lexical_matches(
            &searcher,
            search_query.as_ref(),
            expected_schema.get_field_name(fields.document),
            &mut matched,
            budget,
            |number, address| {
                let Some((term, title)) = literal_term else {
                    return Ok(true);
                };
                let record = &pin.manifest.documents[number];
                let chunk = searcher.doc(address).map_err(io_error)?;
                Ok(gram_match(
                    term,
                    title,
                    record,
                    &language_terms[record.language.as_str()],
                    &chunk,
                    fields.cjk_literal,
                ))
            },
        )?;
        let candidates = if let Some(statistics) = &statistics {
            let source_filter = tantivy::query::TermSetQuery::new(
                usable
                    .iter()
                    .map(|number| Term::from_field_u64(fields.document, *number as u64)),
            );
            let source_filter = tantivy::query::ConstScoreQuery::new(Box::new(source_filter), 0.0);
            let admitted = BooleanQuery::new(vec![
                (Occur::Must, search_query),
                (Occur::Must, Box::new(source_filter)),
            ]);
            searcher.search_with_statistics_provider(
                &admitted,
                &TopDocs::with_limit(limit).order_by_score(),
                statistics,
            )
        } else {
            searcher.search(
                search_query.as_ref(),
                &TopDocs::with_limit(limit).order_by_score(),
            )
        }
        .map_err(|e| budget.check().err().unwrap_or_else(|| io_error(e)))?;
        for (score, address) in candidates {
            budget.check()?;
            let chunk: TantivyDocument = searcher.doc(address).map_err(io_error)?;
            let read = |field| {
                chunk
                    .get_first(field)
                    .and_then(|v| v.as_u64())
                    .ok_or_else(|| error("unavailable", "committed chunk identity invalid"))
            };
            let number = read(fields.document)? as usize;
            if !usable.contains(&number) || matched[number].is_none() {
                continue;
            }
            let record = pin.manifest.documents.get(number).ok_or_else(|| {
                error("unavailable", "committed inventory disagrees with postings")
            })?;
            let wanted = &language_terms[record.language.as_str()];
            if let Some((term, title)) = literal_term
                && !gram_match(term, title, record, wanted, &chunk, fields.cjk_literal)
            {
                continue;
            }
            let start = read(fields.start)?;
            let end = read(fields.end)?;
            if end < start || end - start > CHUNK_BYTES as u64 {
                return Err(error("unavailable", "committed chunk range invalid"));
            }
            let mut file = kernel.representation(pin, record, live[&record.document.key])?;
            file.seek(SeekFrom::Start(start)).map_err(io_error)?;
            let mut bytes = vec![0; (end - start) as usize];
            file.read_exact(&mut bytes).map_err(io_error)?;
            let text = std::str::from_utf8(&bytes)
                .map_err(|_| error("failed", "canonical UTF-8 changed"))?;
            let title_only;
            if let Some((term, title)) = literal_term {
                title_only = title;
                if !title && !text.contains(term) {
                    matched[number] = None;
                    incomplete_representation(&mut result.coverage, "stale");
                    continue;
                }
            } else {
                let body_terms = tokens(&record.language, text)?;
                let title_terms = tokens(&record.language, &record.document.title)?;
                title_only = !wanted.iter().any(|t| body_terms.contains(t));
                if !wanted
                    .iter()
                    .any(|t| body_terms.contains(t) || title_terms.contains(t))
                {
                    matched[number] = None;
                    incomplete_representation(&mut result.coverage, "stale");
                    continue;
                }
            }
            let mut candidate = hit(
                pin,
                record,
                read(fields.unit)? as usize,
                start..end,
                read(fields.ordinal)?,
                Some(score),
                bounded_preview(text),
            );
            if title_only {
                candidate.locator = Locator::Title {
                    start: 0,
                    end: record.document.title.len() as u64,
                    original: record.document.locator.clone(),
                };
                candidate.snippet = bounded_preview(&record.document.title);
            }
            if best.get(&number).is_none_or(|prior| {
                score > prior.score.unwrap()
                    || (score == prior.score.unwrap() && candidate.chunk < prior.chunk)
            }) {
                best.insert(number, candidate);
            }
        }
    }
    for (number, candidate) in best {
        if matched[number].is_none() {
            continue;
        }
        match kernel.verify(
            pin,
            &pin.manifest.documents[number],
            live[&pin.manifest.documents[number].document.key],
            budget,
        ) {
            Ok(()) => result.hits.push(candidate),
            Err(e) => {
                if e.code == "stale" {
                    matched[number] = None;
                }
                incomplete_representation(&mut result.coverage, &e.code);
            }
        }
    }
    result.coverage.matching_documents += matched.into_iter().filter(|m| *m == Some(true)).count();
    Ok(())
}
/// Construct provenance without exposing offsets as binary coordinates.
fn hit(
    pin: &Pin,
    record: &Record,
    unit: usize,
    range: std::ops::Range<u64>,
    chunk: u64,
    score: Option<f32>,
    snippet: String,
) -> Hit {
    let (start, end) = (range.start, range.end);
    let field = record.units.get(unit).and_then(|u| u.field.clone());
    let locator = if let Some(field) = field {
        Locator::Metadata { field, start, end }
    } else {
        Locator::Text {
            start,
            end,
            original: match &record.document.content {
                Content::Representation { fragments, .. } => fragments
                    .iter()
                    .find(|fragment| start >= fragment.start && end <= fragment.end)
                    .map(|fragment| fragment.locator.clone()),
                _ => record.document.locator.clone(),
            },
        }
    };
    Hit {
        key: record.document.key.clone(),
        scope: pin.manifest.scope.clone(),
        revision: record.document.revision.clone(),
        digest: record.document.digest.clone(),
        representation: if record.sidecar.is_some()
            || matches!(record.document.content, Content::Representation { .. })
        {
            "sidecar"
        } else {
            "text"
        }
        .into(),
        representation_digest: record.representation_digest.clone(),
        processor: match &record.document.content {
            Content::Representation { processor, .. } => Some(processor.clone()),
            _ => record.sidecar.as_ref().map(|_| PROCESSOR.into()),
        },
        locator,
        chunk,
        score,
        snippet,
        provenance: record.document.metadata.clone(),
    }
}
/// Preserve UTF-8 while bounding output independently of input size.
fn bounded_preview(value: &str) -> String {
    let mut end = value.len().min(SNIPPET_BYTES);
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    value[..end].to_string()
}
/// Stable representation-local scan ordering.
fn locator_order(locator: &Locator) -> (String, u64) {
    match locator {
        Locator::Title { start, .. } | Locator::Text { start, .. } => (String::new(), *start),
        Locator::Metadata { field, start, .. } => (field.clone(), *start),
    }
}
/// Record bounded aggregate stopping reasons without copying private identifiers.
fn reason(coverage: &mut Coverage, reason: &str) {
    *coverage.reasons.entry(reason.into()).or_default() += 1;
}
/// Record a stopped representation and count an observed stale source exactly once.
fn incomplete_representation(coverage: &mut Coverage, code: &str) {
    coverage.representations_complete = false;
    coverage.stopped_work += 1;
    if code == "stale" {
        coverage.stale_revisions += 1;
    } else {
        reason(coverage, code);
    }
}
/// Preserve the closed text-status vocabulary in coverage reasons.
fn status_reason(status: TextStatus) -> &'static str {
    match status {
        TextStatus::TextExtracted => "text-extracted",
        TextStatus::Partial => "partial",
        TextStatus::Unsupported => "unsupported",
        TextStatus::Failed => "failed",
        TextStatus::ResourceLimited => "resource-limited",
    }
}

/// Stream literals with only query-length overlap. Indexed chunk boundaries have no scan meaning.
fn literal(
    mut reader: impl Read,
    needle: &[u8],
    base: u64,
    budget: &Budget,
    emit: &mut impl FnMut(u64, u64, &str),
) -> Result<()> {
    let mut tail = Vec::new();
    let mut consumed = 0u64;
    let mut buf = [0; CHUNK_BYTES];
    loop {
        budget.check()?;
        let n = reader.read(&mut buf).map_err(io_error)?;
        if n == 0 {
            break;
        }
        let prior = consumed;
        let start = consumed - tail.len() as u64;
        tail.extend_from_slice(&buf[..n]);
        consumed += n as u64;
        for (offset, candidate) in tail.windows(needle.len()).enumerate() {
            if candidate == needle && start + offset as u64 + needle.len() as u64 > prior {
                let begin = base + start + offset as u64;
                emit(
                    begin,
                    begin + needle.len() as u64,
                    std::str::from_utf8(needle).map_err(io_error)?,
                );
            }
        }
        let keep = (needle.len() - 1).min(tail.len());
        tail.drain(..tail.len() - keep);
    }
    Ok(())
}
/// Feed one bounded line at a time so grep read-ahead cannot discard earlier lines
/// when a later line exceeds its heap limit. LF is retained for grep's line semantics.
fn regex_lines(
    reader: impl Read,
    matcher: &RegexMatcher,
    mut base: u64,
    budget: &Budget,
    emit: &mut impl FnMut(u64, u64, &str),
) -> Result<()> {
    let mut reader = BufReader::with_capacity(CHUNK_BYTES, reader);
    let mut line = Vec::with_capacity(LINE_BYTES + 1);
    let mut searcher = SearcherBuilder::new()
        .bom_sniffing(false)
        .heap_limit(Some(LINE_BYTES))
        .build();
    loop {
        budget.check()?;
        let bytes = reader.fill_buf().map_err(io_error)?;
        let ended = bytes.iter().position(|&b| b == b'\n');
        let take = ended.map_or(bytes.len(), |n| n + 1);
        let content_bytes = take - usize::from(ended.is_some());
        if line.len() + content_bytes > LINE_BYTES {
            return Err(error("resource-limited", "regex line budget exhausted"));
        }
        line.extend_from_slice(&bytes[..take]);
        let eof = bytes.is_empty();
        reader.consume(take);
        if ended.is_some() || eof {
            if !line.is_empty() {
                let mut sink = RegexSink {
                    matcher,
                    base,
                    emit,
                    budget,
                };
                searcher
                    .search_slice(matcher, &line, &mut sink)
                    .map_err(|_| error("resource-limited", "regex scan budget exhausted"))?;
                base += line.len() as u64;
                line.clear();
            }
            if eof {
                return Ok(());
            }
        }
    }
}
/// The grep searcher reports matching lines; the matcher enumerates each occurrence.
struct RegexSink<'a, F> {
    matcher: &'a RegexMatcher,
    base: u64,
    emit: &'a mut F,
    budget: &'a Budget,
}
impl<F: FnMut(u64, u64, &str)> Sink for RegexSink<'_, F> {
    type Error = std::io::Error;
    fn matched(&mut self, _: &Searcher, matched: &SinkMatch<'_>) -> std::io::Result<bool> {
        self.budget.check().map_err(std::io::Error::other)?;
        let bytes = matched
            .bytes()
            .strip_suffix(b"\n")
            .unwrap_or(matched.bytes());
        let text = std::str::from_utf8(bytes).map_err(std::io::Error::other)?;
        self.matcher
            .find_iter(bytes, |m| {
                if self.budget.check().is_err() {
                    return false;
                }
                (self.emit)(
                    self.base + matched.absolute_byte_offset() + m.start() as u64,
                    self.base + matched.absolute_byte_offset() + m.end() as u64,
                    &text[m.start()..m.end()],
                );
                true
            })
            .map_err(std::io::Error::other)?;
        self.budget.check().map_err(std::io::Error::other)?;
        Ok(true)
    }
}

/// Global scan ordering is independent of caller scope order.
fn scan_order(a: &Hit, b: &Hit) -> std::cmp::Ordering {
    a.key
        .cmp(&b.key)
        .then(a.representation.cmp(&b.representation))
        .then(locator_order(&a.locator).cmp(&locator_order(&b.locator)))
        .then(a.scope.cmp(&b.scope))
}

/// Inspect syntax before the grep builder removes LF from classes; removal would silently change a request.
struct RejectLf;
impl regex_syntax::ast::Visitor for RejectLf {
    type Output = ();
    type Err = ();
    fn finish(self) -> std::result::Result<(), ()> {
        Ok(())
    }
    fn visit_pre(&mut self, ast: &regex_syntax::ast::Ast) -> std::result::Result<(), ()> {
        if matches!(ast, regex_syntax::ast::Ast::Literal(literal) if literal.c == '\n') {
            return Err(());
        }
        Ok(())
    }
    fn visit_class_set_item_pre(
        &mut self,
        item: &regex_syntax::ast::ClassSetItem,
    ) -> std::result::Result<(), ()> {
        use regex_syntax::ast::ClassSetItem;
        if matches!(item, ClassSetItem::Literal(literal) if literal.c == '\n')
            || matches!(item, ClassSetItem::Range(range) if range.start.c == '\n' || range.end.c == '\n')
        {
            return Err(());
        }
        Ok(())
    }
}

/// A primary query or one field-specific gram query awaiting canonical verification.
type ScoredQuery<'a> = (Option<(&'a str, bool)>, Box<dyn TantivyQuery>);
