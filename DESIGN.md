---
name: Omni Knowledge Desktop UI
kind: design.md
status: Accepted
updated: 2026-12-30
canonical: Root guide for presentation in the Omni Knowledge NSH shell
sources:
  - docs/specs/product.md
  - docs/specs/service.md
  - docs/specs/search.md
  - docs/specs/storage.md
  - docs/specs/history.md
  - apps/omni-shell/README.md
  - assets/brand/omni-mark.svg
  - assets/brand/app-icon.svg
tokens:
  color-roles:
    accent: "--accent-background-color-default"
    accent-text: "--accent-content-color-default"
    on-accent: "--text-color-on-accent"
    on-negative: "--text-color-on-negative"
    text-primary: "--text-color-primary"
    text-default: "--text-color-default"
    text-secondary: "--text-color-secondary"
    surface-page: "--surface-page"
    surface-card: "--surface-card"
    surface-sunken: "--surface-sunken"
    layer-1: "--background-layer-1-color"
    separator: "--separator-color"
    border: "--border-color-default"
    selected: "--highlight-selected"
    overlay-hover: "--overlay-hover"
    surface-skeleton: "--surface-skeleton"
    informative: "--informative-color"
    notice: "--notice-color"
    positive: "--positive-color"
    negative: "--negative-color"
    neutral: "--neutral-color"
    negative-fill: "--negative-background-color"
    highlight: "--search-hit-background"
    diff-added: "--diff-added-background"
    diff-removed: "--diff-removed-background"
  status:
    informative: running · executing · in progress · streaming
    notice: needs review · awaiting approval · awaiting plan approval · blocked
    positive: done · completed · approved · ready
    negative: failed · rejected · error
    neutral: idle · paused · draft · queued · cancelled
  appearance:
    mode:
      system: "Follow the operating system (default)"
      light: "Paper"
      dark: "Noir"
    style:
      classic: "Omni green on paper and OpenKit gold on warm black"
  typography:
    family-sans: '-apple-system, BlinkMacSystemFont, "SF Pro Text", "Noto Sans", "PingFang SC", "Hiragino Sans GB", "Noto Sans CJK SC", sans-serif'
    family-code: 'ui-monospace, "SF Mono", Menlo, "Noto Sans Mono", "Noto Sans Mono CJK SC", monospace'
    base: "0.875rem desktop · 1.0625rem touch"
    scale: "OpenKit desktop and coarse pointer sizes with Omni reading text and details in §5"
    weights: "400 / 500 / 700 / 800"
  radius:
    sm: "4px"
    default: "8px"
    lg: "10px"
    xl: "16px"
    full: "9999px"
  spacing:
    scale: "2 · 4 · 8 · 12 · 16 · 24 · 32 · 40 · 48 · 64 (px)"
    control-height: "24 sm · 32 md (default) · 40 lg desktop, 30 · 40 · 50 touch"
    min-touch: "44px"
  layout:
    min-viewport: "600×600"
    posture: "Desktop first"
    reading-measure: "42rem maximum"
  icons:
    set: "Spectrum workflow or Remix Icon"
    render: "Monochrome currentColor"
  logo:
    mark: "Omni green vortex and stars"
    assets: "assets/brand/"
---

# Omni Knowledge — Design Guide (DESIGN.md)

The product owner accepted this guide on 2026-12-30 for the NSH desktop shell on Linux and macOS.
It governs presentation and interaction. Acceptance does not establish implementation or platform qualification.
The [product requirements](docs/specs/product.md) and the domain contracts in §17 own behavior, access, durable data and recovery.
The [shell guide](apps/omni-shell/README.md) describes what runs today.
This design leaves the retained native desktop and its requirements intact.

---

## 1. Overview — what Omni Knowledge is, and what the UI must be

Omni Knowledge lets people read original files and curate Open Knowledge Format (OKF) Markdown pages in a local library.
Start in the library or offer **Open library**.
From a passage, a reader needs to know where it came from, whether it still applies and what replaced it.
A curator can save a direct edit in one step and must inspect a proposal before publishing it.

```text
Library → folder or search result → page at a revision → facts, links and History
                                 → source at a verified version
Library → proposal → inspected changes → human confirmation → published revision
```

---

## 2. Design principles

1. Give the text the most space. Keep one reading column and put actions beside their subject.
2. Put provenance before prose. Keep a proposed change visibly separate from the published page.
3. Show the native owner's answer. Distinguish an empty answer from an incomplete search, a denial and a failure.
4. Preserve the person's place, selection and draft across delays. Ask for attention when a decision matters.
5. Pair every state with words. Keep the same action, name, keyboard behavior and status family across themes.
6. Keep unsupported actions out of navigation. Explain a temporary block where the action belongs.

---

## 3. Information architecture & app shell

### 3.1 Left sidebar — navigation and persistent context

Use one 240px sidebar with the green Home mark, the library name and **Switch library**.
Show Browse, Rules and Review above the folder tree, Import beside the tree and Settings at the foot.
Use the same sidebar for Settings with **Back to app**, Appearance and Index.
Keep one search row at the top of the workspace, available when the sidebar closes. Use it for every search method and filter.
The compact bottom row identifies the selected library and shows index status, known age and the explicit refresh action.
Settings presents the same index action in context.

### 3.2 Main panel — the focused work surface

Show the path, title, trust line (§9.5), then the body.
Group Edit and the Facts toggle with the heading.
Search replaces the tree with ordered results.
Opening a hit retains the applied search and a way back to that result.
History, Backlinks and comparison open from the page.
Use a split only to compare versions when both remain readable.

### 3.3 Right Side panel — optional auxiliary index

Facts mirrors the page's provenance, related links and revision.
Keep eligibility, required warnings, conflict resolution and decisions in the main flow.
Closing the panel must leave all journeys available.

### 3.4 Viewport floor — desktop workbench, 600×600

Keep the body, trust line, available Edit action and search reachable at the floor.
Use the drawer and panel rules in §12.

---

## 4. Color & the theme system

### 4.1 Core semantic roles

The front matter names the CSS properties. This table supplies their opaque sRGB values.
Use the same roles for both schemes (D-001).

| Role | Light | Dark | Use |
|---|---|---|---|
| `accent` | `#265B38` | `#FFC233` | Main action and focus |
| `accent-text` | `#194E2F` | `#FFD65E` | Links and current navigation |
| `on-accent` | `#FFFFFF` | `#1E1B14` | Accent label and icon |
| `on-negative` | `#FFFFFF` | `#FFFFFF` | Destructive confirmation label |
| `text-primary` | `#1E1B14` | `#F3F7EF` | Titles and strong copy |
| `text-default` | `#292F26` | `#ECEBE2` | Prose and controls |
| `text-secondary` | `#495542` | `#C8C7BA` | Supporting text, hints and icons |
| `surface-page` | `#F3F7EF` | `#1E1B14` | Canvas and reading surface |
| `surface-card` | `#FFFFFF` | `#302C23` | Fields, dialogs and alerts |
| `surface-sunken` | `#EAF0E4` | `#26231C` | Sidebar and tags |
| `layer-1` | `#EAF0E4` | `#26231C` | Facts and decision panels |
| `separator` | `#D1DBCA` | `#494539` | Decorative hairline only |
| `border` | `#66745F` | `#A49D8A` | Required control boundaries |
| `selected` | `#CDE8BA` | `#493A1C` | Selected row or option |
| `overlay-hover` | `#DFEBD7` | `#39352B` | Hovered row or quiet command |
| `surface-skeleton` | `#D1DBCA` | `#494539` | Placeholder only |
| `informative` | `#214D87` | `#A9CEFF` | Running |
| `notice` | `#794004` | `#FFC68E` | Blocked or needs review |
| `positive` | `#225B30` | `#A6D38F` | Completed |
| `negative` | `#952A24` | `#FFAFA6` | Failed |
| `neutral` | `#495542` | `#C8C7BA` | Idle or draft |
| `negative-fill` | `#952A24` | `#D53D31` | Destructive confirmation only |
| `highlight` | `#FFD860` | `#534018` | Omni match, with text or a marker |
| `diff-added` | `#E0F0D6` | `#263D23` | Omni addition with plus sign |
| `diff-removed` | `#FCE5DF` | `#4B2D28` | Omni removal with minus sign |

### 4.2 Status colors — the status vocabulary

Use the five OpenKit families and words in the front matter.
Informative is blue, Notice orange, Positive green, Negative red and Neutral gray.
A StatusLight pairs the family dot with default text.
A categorical Badge uses family ink on a subtle surface.
An action colour says nothing about page validity.
For example, a draft is Neutral, a proposal awaiting approval is Notice and a successful publication is Positive.

### 4.3 Identity — Omni provenance

Use the words Page, Source and Proposal with their respective facts.
A neutral Tag identifies origin. Reserve status for the separate lifecycle or operation.
Omni has no worker colour roster.

### 4.4 Prohibitions and measured contrast

Use semantic properties only in components. Keep gradients inside the supplied marks.
Never rely on a tint, hairline, skeleton, decoration or logo to identify a control, state or selection.

The following checks use the Web Content Accessibility Guidelines (WCAG) 2.2 AA relative luminance formula.
Linearize each sRGB channel at 0.04045, weight by 0.2126, 0.7152 and 0.0722, then divide the lighter luminance plus 0.05 by the darker plus 0.05.
Require 4.5:1 for text and 3:1 for control boundaries, indicators, meaningful icons and focus.
Compare before rounding. Ratios below are to one.

The base set is page, card, sunken, layer 1, selected, hover, highlight and both diff backgrounds.
For each minimum below, the worst base is highlight in both schemes.
Use solid values at rest, hover, press and focus. Underline filled action labels on hover and show a pressed inset edge in the label colour.
Give disabled controls secondary text and a border on sunken with an adjacent reason.

| Pair or minimum across the base set | Light | Dark |
|---|---:|---:|
| Primary / default / secondary text | 12.47 / 9.97 / 5.73 | 9.16 / 8.30 / 5.83 |
| Accent text / accent focus or fill boundary | 7.02 / 5.78 | 7.11 / 6.16 |
| Border | 3.61 | 3.67 |
| Informative / notice / positive / negative / neutral ink | 6.16 / 5.98 / 5.85 / 5.79 / 5.73 | 6.13 / 6.49 / 5.83 / 5.64 / 5.83 |
| On-accent on accent | 7.97 | 10.65 |
| On-negative on negative-fill / fill against card only | 7.97 / 7.97 | 4.62 / 3.01 |
| Page and primary text, either direction | 15.84 | 15.84 |

Confine negative fills to card-backed confirmations. For neutral filled actions and inverse messages, swap primary text and page.
Use page ink for focus against an inverse surface and accent against the base set.
Keep the 2px outline gap clear. Use primary text over selected for text selection.

Both logo ramps **fail** as text, focus, required boundaries or meaningful icons against white.
White labels on those same fills also fail.
Use the following swatches only in the stated roles or inside the original art.

| Mark swatch | Against white | Against Noir `#1E1B14` | Permitted use outside the mark |
|---|---:|---:|---|
| `#F3F7EF` | 1.08 | 15.84 | Paper canvas, Noir heading |
| `#CDE8BA` | 1.33 | 12.97 | Light selected background |
| `#A6D38F` | 1.70 | 10.09 | Dark positive ink |
| `#79AA68` | 2.71 | 6.35 | Brand only |
| `#EE9F00` | 2.19 | 7.85 | Brand only |
| `#F7B400` | 1.83 | 9.40 | Brand only |
| `#FFC233` | 1.61 | 10.65 | Dark accent fill with Noir ink, dark focus |
| `#FFD65E` | 1.40 | 12.30 | Dark links |
| `#FFD860` | 1.38 | 12.47 | Light match background |

### 4.5 Appearance — mode and style

Offer System (default), Light and Dark under **Settings → Appearance** as labelled radio cards with live samples.
System follows changes to the operating system. Apply an explicit override immediately.
Pin each sample to its own scheme. Previewing a sample never changes the choice.
Omni uses one Classic style, Paper and Noir. Keep appearance local to the shell and outside library content.
Expose persistence only through supported host preferences.

### 4.6 Token bridge

One shell theme layer maps §4.1 onto the front matter properties for the picker page, reader and editor.
Check both schemes against this table. Do not maintain a second palette in a component.
The seven existing host inputs are `text-primary`, `text-default`, `text-secondary`, `surface-page`, `surface-card`, `separator` and `border`.
Load the theme after the reader stylesheet.
Set the colour scheme metadata and root `color-scheme: light dark`, pin the resolved scheme on override and include native fields and scrollbars.
Set body margin to zero, page background, default text and the base sans font. Make form controls inherit the font.
Apply §§5–7 and §12 to the existing fixed control heights, radii, type, gaps and grids.
Check the computed grid, first search control, focus and typography in the packaged WebView. A loaded stylesheet alone cannot prove that the host supplied its variables.

---

## 5. Typography

Use the system stacks in the front matter, with Latin faces first and PingFang SC or Noto Sans CJK SC for Chinese.
Use local fonts only. Use one line height for Chinese, English and mixed prose (D-002).
Set the content language where known. Keep natural punctuation and line breaks.

| Role | Desktop / coarse pointer in rem | Weight | Line height |
|---|---|---|---|
| Page and dialog title | 1.375 / 1.6875 | 800 | 1.23 |
| Section heading | 1.125 / 1.375 | 800 | 1.23 |
| Reader prose and multiline input | 1 / 1.1875 | 400 | 1.8 |
| Body and controls | 0.875 / 1.0625 | 400 body, 500 navigation, 700 buttons | 1.5 body, 1.3 controls |
| Field labels and help | 0.75 / 0.9375 | 400 | 1.5 |
| Omni facts, mixed-script labels and badges | 0.8125 / 0.9375 | 400, 700 for badges | 1.5 |
| Code, paths, revision IDs and diffs | 0.8125 / 0.9375 | 400 monospace | 1.5 |

Use zero letter spacing. Scale with user text size. Allow controls to grow for wrapping and zoom.

---

## 6. Spacing, sizing & shape

Use the front matter ramp. Give panes 16px insets and prose up to 32px padding.
Use M by default, S for dense commands and L for the primary search field and adjacent action.
Keep desktop targets at least 24×24px except inline text links.
On a coarse pointer extend small targets to 44×44px without overlap and leave at least 8px between controls.
Use full radius for pill Buttons, 8px for fields, ActionButtons, navigation and menus, 4px for badges and 10px for dialogs and cards.
Give text Buttons at least three times their height in width and 12/16/20px horizontal padding for S/M/L (15/20/25px on touch).
Use 1px borders and 2px emphasis without shifting content.

---

## 7. Elevation & motion

Separate resting surfaces with tone or a hairline. Keep cards flat.
Use `0 4px 12px rgb(0 0 0 / 14%)` for floating menus and toasts and `0 12px 40px rgb(0 0 0 / 24%)` for dialogs.
Add a border to floating surfaces in dark mode.
Use 130ms for hover or press, 160ms for controls and 190ms for overlays with `cubic-bezier(0.45,0,0.4,1)`.
Replace pages and results immediately. Stop transitions and animations under reduced motion.
Use a solid 2px focus-visible outline with a 2px offset on the drawn control or composite field.
Keep it visible in forced colours and clear of clipping and sticky elements.

---

## 8. Iconography & logo

### 8.1 UI icons

Use local monochrome workflow icons tinted with `currentColor`.
Use 16/20/22px icons for S/M/L (18/24/28px on touch).
Use established symbols with accessible names and hover and focus hints. Prefer words for unfamiliar actions.

### 8.2 The Omni Knowledge logo

Keep the supplied [green mark](assets/brand/omni-mark.svg) and [app icon](assets/brand/app-icon.svg) unchanged in both themes.
Preserve the three open bands, three stars, aspect ratio and original gradients.
Keep the mark static. Give its Home control a visible name and its own focus outline.
OpenKit contributes the Noir and gold palette. Use Omni artwork for identity.

---

## 9. Components & patterns

### 9.1 Library choice and tree (Omni)

Open one library per window. Use the explicit launch root, then the environment choice, then the last valid picker choice.
Only a successful picker choice changes the remembered selection. Cancel leaves the prior library intact.
Offer the native picker on first use, from File → Open Library and from Switch library.
Show the name, selectable location and declared text root. Distinguish missing, invalid and inaccessible paths without exposing protected content.
Opening a folder never initializes it.

Browse direct children with native Browse. Read pages and follow links under the declared `pages/` or `wiki/` root.
Opening mapped wiki pages must keep Edit hidden while the writer refuses them.
Omit internal state and excluded entries. Show partial coverage, unsupported continuation and limits at the affected branch.
Expand folders in place and keep the selected leaf distinct from keyboard focus.

### 9.2 Search and filters (Omni)

Use one labelled query with **Clear search** inside it. Clear resets query and tag restrictions and restores the live tree.
Use independent method toggles below it. Start with full text (BM25). Label grep as regular expression.
Split keywords at either ASCII or Chinese commas, trim, drop empties and deduplicate without case by default.
Any keyword can match through any selected method. Explain a missing method before submission.
Distinguish the exact Tags method from **Require all tags**, which intersects complete values before limiting, including with grep.
Show only methods and field filters supported by Query. Never parse tags, filter a ranked subset locally or silently drop a failed method.

In a governed library, default to eligible pages. Make inactive inspection and source inclusion explicit, independent choices.
In an ordinary library, identify results from the published index as sources.
Separate draft controls from the last successful applied request. Keep the previous authorized results under their original conditions on failure.
Show coverage, limit, stopping reason and known generation separately from file count.
An incomplete search with zero hits cannot establish absence.

Keep native order. Reveal the first 50 files and offer more from the same result when available.
Show title, kind, status, path, distinct locations and matched passage with marked terms.
Use a text marker or underline as well as the hit tint. Keep front matter out of passages.
Label unlocated metadata separately. Do not fabricate a match or line.
Open numbered evidence at the exact location, counting the header. Keep formatted reading available.
If the location or version no longer matches, report stale evidence.

### 9.3 Buttons, status, fields

- **Button** uses a pill. Use at most one visible `accent` per view, `primary` for strong neutral actions, `secondary` for Back or Cancel and `negative` only for destructive confirmation. Default to fill except for secondary outline. Use the role ink or border on the base for outline styles.
- **ButtonGroup** wraps with 16px gaps. Keep labels intrinsic except in sheet footers.
- **ActionButton** handles toolbar and row commands. Use medium weight, gray fill or quiet until hover and a square for icon-only actions.
- **ToggleButton** uses `aria-pressed` and neutral primary fill when selected. Quiet toggles use row selection. **ActionGroup** has a label and 8px gaps, 14px for small touch actions.
- **Disclosure** uses a quiet start-aligned ActionButton with a chevron and `aria-expanded`.
- **StatusLight** uses a 10px dot or 8px small (12 or 10 on touch) and plain text, without fill.
- **Badge** has a 20px minimum height for short categorical facts. **CountBadge** is round and absent at zero. **Tag** is a 24px neutral, non-interactive context label.
- **Tooltip** uses inverse colours, at most 160px wide (200 on touch). Show on hover and focus. Keep essential facts available without it.
- **TextField**, **Picker**, **Switch** and **RadioGroup** share M sizing. Align adjacent actions. Use regular secondary labels above, help or errors below and distinct default, focused, filled, invalid and disabled states.
- Use a 26×16px Switch track (34×20 touch) with inset handle and a 14px radio (18 touch) with a thick selected ring. Picker selection uses tint and bold type.

### 9.4 Navigation rows and count badges

Use hover tint on pointer entry. Mark the current row with selected background, bold accent text and an accessible current or selected state.
Preserve full accessible names and show long names on keyboard focus and hover.
Show a Review count only from an authorized result. Withhold uncertain counts.

### 9.5 Reader and facts (Omni)

Use only eligible, revision-bound reads for current pages. Recheck access and visibility on delivery, including older revisions.
If the accepted text is A and the working file changes to B, never present B as published.
Use native verification and a matching range read for a source. Never substitute loose files when proof fails.
Put kind, lifecycle or warning, revision and known publication time directly under the title.
Do not assign a publication date, governed status or revision to an original or pointer.

| Owner fact | Visible treatment |
|---|---|
| Eligible active page | Quiet Page label with revision. Keep active in Facts. |
| Review due (`stale_review` from `review_by`) | Notice, “Review due”. This alone leaves the page current. |
| `stale_after` elapsed or `valid_until_event` fired | Withdraw from current results. Give the permitted reason on direct open. |
| Readable inactive page | In explicit inspection, label Draft or Archived as Neutral, Superseded as Notice with permitted successor links. Keep it read-only. |
| Invalid, deleted, denied, excluded or withheld | No body, snippet, link, hidden count or identifying explanation. Inactive inspection cannot restore access. |
| `ungoverned_source` | Source Tag and plain “Source text. No publication review.” Distinguish original and pointer. |
| Proposal | Proposal Tag and review state. Never substitute the candidate for accepted text. |

Render page Markdown with semantic headings, paragraphs, lists, quotes, links, code and tables.
Project the header into Facts and omit it from formatted reading.
Keep raw HTML inert. Do not load external images, execute scripts or send content off device.
Use explicit safe navigation for anchors, permitted library links and external browser links.
Show unsupported preview and available metadata when text is unavailable.

Use labelled facts from the same revision, including page ID, type, scope, status, review, sensitivity, freshness, validity, eligibility, dates, events, sources and supersession links when supplied.
Omit absent optional facts. Never infer eligibility from one field.
For OKF 0.2, show `openkit_status` separately from projected OKF `status`. Distinguish authored `supersedes` from reverse links.
For 0.3, preserve `draft`, `stable` or `deprecated` and the owner's successor and lifecycle projection.
Keep attribution, verification, review and freshness separate. Only show currently readable references.

### 9.6 Edit and conflict (Omni)

Show Edit only for a complete eligible page at an accepted base when the native writer supports that library, path and session.
Hide it for unsupported wiki writes, originals, pointers, reserved `index.md` and `log.md`, proposals and historical views.
The downloaded reader build hides Edit and Import everywhere. Offer Import only with the editor's native copy capability.

Use one multiline editor for the complete authored text, including the header.
Keep the original bytes, library, logical page, path and base revision with the draft.
Save a document that uses carriage return plus line feed (CRLF) throughout with CRLF.
Use line feed (LF) for all other documents, including mixed endings and lone carriage returns.
Opening a page, switching pages, cancelling input or restoring a draft never writes the file.
Preserve the presence or absence of a final newline unless the person edits it.
Outside the person's edits, this newline policy and the writer's required marks, preserve every byte, including unknown YAML, comments, quoting, order, whitespace and Unicode sequences (D-003).

Show Unsaved, Saving, Saved or the specific failure. Returning to the accepted bytes clears Unsaved.
For an ordinary human edit, **Save** publishes in one step through the trusted native `CuratorSave` operation.
Offer **Review changes** beside Save as an optional comparison.
Compare first if the person asks, the candidate contains meaningful changes beyond the edit or the page or its governance changed.
Keep the exact revision the person saw. The [History owner](docs/specs/history.md#minimal-proposal-branches) can integrate on the current accepted head after changes to other pages alone.
A change to the page, accepted library marker or accepted scope schema at any intervening first-parent step requires conflict resolution, even if later restored.
Required automatic OKF 0.3 attribution alone does not add a confirmation step.
Block Save if preparation or installation would change any other bytes.
Unchanged content and exact historical restores retain the owner's original attribution under the [History rules](docs/specs/history.md).
Before notification, the native host records the operation ID, selected library, page, seen base, draft revision and exact submitted text at the trusted gesture.
Until the outcome is settled and seen, keep it available by ID across page changes, missed notifications and WebView reloads.
While a Save is running or its outcome is unknown, block another Save on that page. Never resend a write to recover its status.
Proposal approval always requires the complete comparison in §9.9.
One changed Save produces one accepted integration commit. An unchanged Save produces none.
After Save, report publication, revision and any automatic marks in one line. Put the details in Facts, including changes to `generated.by`, `generated.at` and `x-openkit-review-state`.
Use the exact saved text, revision and corrections from the same publication result. A second read cannot establish what this operation saved.
Show publication, refusal, conflict or unknown outcome even if the person has moved to another page. Respect current access before showing any details.
On conflict retain the losing draft and original base, show the current revision and offer **Compare** and **Copy draft**.
Show the winning text only after a permitted read. Allow explicit reconciliation against a freshly read base and a new confirmation.
Never overwrite the winner, silently change the base or discard the draft on failure.

### 9.7 Import, History and Backlinks (Omni)

- **Import** uses an explicit file choice. Show the name, byte size and actual destination in `raw/`. Copy exact bytes without changing the input or replacing an existing file. On collision keep both originals intact and ask for another name. On success reopen the actual parent and identify the new source, even from a search or authored folder. Report pending indexing separately.
- **History** lists the selected page's accepted commits, absolute local times and affected paths. Keep author and committer names and emails out of the panel. Label a permitted earlier read Historical with the exact revision and current access checks.
- **Backlinks** shows **Linked from** on the target. List each readable linking page once by its authored title and visibly mark inactive ones **Inactive**. Include actual links and citations. Succession alone is insufficient.

Use the target's native facts at the selected accepted revision, including the titles and eligibility from that revision.
Require current read access to both endpoints. Omit hidden sources without a count or placeholder.
Only a successful empty list means “No page you can open links here.”
Follow the page ID through a fresh authorized read and offer Back to the target.
Protect drafts on both pages. Never use a restored draft's old links as current facts.
Reopening after publication reflects added and removed links.

### 9.8 Rules (Omni)

Show applicable guidance from one **accepted library publication only**.
For a task, collect relative target paths, role, work type and phase (Derive or Apply).
Use the native result for global, exact role and type matches and directory subtrees bounded by path components.
Show each matching Rule or Lesson once in native order with its scope and match reason.
Identify examples as Lessons. Withhold implementation examples, including their counts and references, during independent derivation.
For exact subjects, show their union once per Rule in canonical page ID order.
Display the publication revision, budget, whole returned pages and completion state.
Distinguish incomplete selection from deferred text. Show permitted omitted IDs when the next whole entry does not fit.
Open supplied references only at the same library, revision, page and digest after rechecking access.
An incomplete answer cannot start a brief. Offer an explicit new request with a suitable budget.
Only a successful complete empty response means no applicable guidance in that scope.
Invalidate current results on scope or revision change. Never substitute a prior success for a failed read.

An ordinary reviewed page may cite a repository path and revision. Keep the citation with that page.
It establishes no claim about a current checkout. The Rules view neither reads a working tree nor grants authority.

### 9.9 Review and publish (Omni)

Open a pending proposal from Review. Show the proposal ID, expected base, candidate commit, all affected paths, complete diff and its digest.
Use a unified escaped diff with line numbers, explicit plus and minus signs and added and removed backgrounds.
Keep whitespace, end-of-file differences and attribution visible. Make the full values selectable.
Give a missing, truncated, changed or outdated comparison a reason and block Publish.
An outdated proposal remains inspectable. Require a new current candidate and fresh inspection before approval.

**Publish proposal** requires a human in a bound native session.
Bind `confirm_merge` to that exact tuple against the current head and expected file versions through History's confirmed integration.
A page message, agent proposal or previous approval cannot supply confirmation.
Only report publication after the owner confirms the operation. Distinguish the recorded commit from whether the home still matches.
Leaving Review makes no decision. Do not invent a rejection command.

### 9.10 Toast

Use a dismissible inverse bottom-centre Toast for background completion with View and Close.
Use at least 340px where space permits. Keep decisions and failures inline at their source.

### 9.11 Page scaffolding and Settings

Centre work pages up to 1080px with 24px gaps. Group related controls once. Avoid nested cards.
Apply §4.5 in Appearance.
In Index show the selected library, current selection, known freshness, coverage and **Refresh index**.
Run only the native lexical refresh for that selected library, with embeddings off.
Report progress while typing and reading remain available.
Show the published file count on completion and use the new generation on the next search.
If work stops before publication, label the previous generation explicitly or report a missing index.
Opening, searching and changing appearance never trigger a refresh.

### 9.12 System states and action outcomes

Use static neutral skeletons shaped like the incoming rows with an accessible loading message.
Use an empty title, one guidance line and one relevant action only after a successful empty read.
Use one **InLineAlert** per cause with a 2px family border, heading, trailing family icon and card fill.
Explain the object, cause and next action. Keep relevant input.
Offer **Try again** only for safe retries. Mark failed fields invalid and associate their messages.

When the bridge disconnects, show a persistent banner with a reconnect action.
Keep only still-permitted prior content, label it stale and block dependent actions. Clear revoked data immediately.
Announce pending and settled outcomes. Prevent duplicate submission while pending.
A lost reply after submission means **Outcome unknown**. Inspect the original operation before another attempt.
Resume only when the owner proves the same operation and inputs are safe to resume.
Keep competing versions and recovery instructions visible. Never replay a write automatically.

### 9.13 Per-surface state matrix

The disconnected column supplements the global banner and write block in §9.12.

| Surface | Loading or pending | Empty or initial | Error or blocked | Disconnected |
|---|---|---|---|---|
| Library choice | Checking folder | Open library | Missing, invalid or no permission, choose again | Retain selection intent |
| Browse | Child rows | Empty folder | Inline branch cause or partial list | Stale tree |
| Read and Facts | Title and lines | Select a page | Unavailable, stale or unsupported | No current claim |
| Search and filters | Result rows | No matches, clear filters | Keep applied conditions, show limits | Preserve query |
| Edit | Saving and base | Unchanged | Keep draft, compare conflict | Draft retained, inspect pending save |
| Import | Copy in progress | Choose file | Collision, size limit or denial | Check destination before retry |
| History | Revision rows | History absent | Distinguish denied from failed | Stale list only |
| Backlinks | Linking titles with inactive labels | No page you can open links here | Links unavailable | No current count |
| Rules | Guidance rows | Enter scope or no applicable guidance | Show incomplete or failed read | Cannot use as current |
| Review and publish | List, diff or publishing | No pending proposals | New comparison required or recovery | Hold decision, inspect outcome |
| Settings | Checking or refreshing | No index yet | Incomplete, failed or unavailable | Local appearance remains usable |

### 9.14 Reference-backed surface composition

Compose these surfaces from the Omni interaction patterns and controls in §§9.1–9.11.
Use the same fields, rows, alerts and decisions for the same task at every width.
A specimen demonstrates presentation. Only the owning operation can establish authority or success.

### 9.15 Overlays, tabs and data surfaces

- **Dialog** uses a title, 24px inset and 400/480/640px widths, default 480px and minimum 288px. End-align Cancel before the main action. Below 800px use a full-height square sheet with stacked full-width actions, main first.
- **Popover** and **Menu** use 8px inset, M rows, labelled sections, a description and a trailing shortcut slot.
- **Tabs** use M height, 24px gaps (30 touch), bold selected text and a 2px indicator above a hairline.
- **Table** uses a subdued bold header, 40px rows (50 touch), hairlines and 12px cell insets with 16px edges. Put row commands in one trailing quiet menu.
- **Progress** and **Meter** pair a label and value over a rounded 6px track (8 touch), or 4px small (5 touch). Show counts only when known.

---

## 10. Interaction patterns

### 10.1 Navigation, drafts and late replies

A root change invalidates previous requests and clears results, tree, selection, facts, alerts and approval context before displaying new data.
Keep interrupted drafts only in window memory under their original root, library and page with their exact base, selection, undo history and unresolved state.
Keep undo and redo through navigation and library switches until the draft is discarded, closed after a confirmed save with no newer edits, or the window ends.
Avoid reloading the WebView. After a reload, recover the text and base already held by the host. Undo history stays in the original window model.
Restore only after rechecking access and identity. A matching path in another library is insufficient.
Check for withdrawal within seconds without waiting for input and check again immediately before delivery.
A newer access number removes withdrawn content and dependent entries from every surface. Reject older replies.
Hide withdrawn drafts, retain them in memory and say “Unsaved text is kept while this window is open.” Reveal them only after fresh authorization.
A disconnected host allows continued typing. Identify actions that require reconnection. A missing page or damaged History is a local failure.
Guard closing the window or discarding changes with an explicit warning about unsaved drafts. Cancel returns to editing.

Within one root, accept a response only for the latest matching request and still-current intent, even after A → B → A.
Apply this to errors, pagination, previews, comparisons, status and focus as well as successful reads.
Bind pages of results to the same query, revision and cursor.
A late save, import or reread may settle its own operation but must never replace newer typing, clear a newer draft or navigate away from a later choice.
Keep edits made during Save unsaved and advance their base to the confirmed revision.
Apply automatic corrections under newer edits without adding an undo step. Where lines overlap, keep the person's text and show the difference.
Require a new native gesture for the next Save.

### 10.2 Keyboard and Chinese input

Use Command on macOS and Control on Linux for Mod.
Preserve native text selection, word movement and clipboard behavior. Bind editor undo and redo to the draft across view changes.

| Key | Action outside composition |
|---|---|
| Mod+O / Mod+K | Open the native library picker / focus search, opening its surface if needed |
| Tab / Shift+Tab | Move through visible controls in reading order in either direction |
| Up / Down, Home / End | Move in the focused tree or results, including the first and last row |
| Right / Left | Expand or enter a tree branch / collapse or go to its parent. Move between tabs in a tab list. |
| Enter / Space | Open the focused result or activate the focused control per native behavior. Enter submits search and inserts a newline in the editor. |
| Mod+S | Save the active eligible draft with the same comparison rules as the button |
| Escape | Dismiss the top transient surface or cancel confirmation. Never discard text or publish. |

Let the input method editor (IME) own composition in every text field, including filters, subjects and the multiline editor.
Keep provisional input and the candidate window anchored at the caret. Do not remount, reformat or replace the field.
Suppress app shortcuts, submit, save, navigation and dismissal through the candidate-committing event, including a trailing Enter or Escape.
Respect composition even when key events and composition end arrive in different orders.
Consume the final committed text once. Cancellation restores the prior text and selection.
Verify candidate choice, cancellation, punctuation, mixed Chinese and English, paste and undo with native input on both platforms.

---

## 11. Build scope — project accepted contracts

This guide describes the target journeys. It makes no delivery claim.
Keep reader and curator capabilities distinct. Enforce the same boundaries in the native owner.
Expose lifecycle filters, incoming links and review actions only when their native projections and permissions exist.
Keep every unsupported route and control unpublished. A temporarily unavailable supported action stays visible with a reason.

For acceptance, exercise each journey in packaged Linux and macOS windows with keyboard and Chinese input.
Capture both schemes at desktop width and check 1100px and 600×600.
Include two roots with the same page name, a changed working copy, out-of-order replies, one-character edits in uniform CRLF and mixed files, an intervening publication on the same page and on a sibling, import collision, link removal and incomplete Rules.
Inspect actual reopened bytes and the accepted revision after Save. Browser samples cannot establish packaged behavior.

---

## 12. Responsive behavior

At 800px and above keep the sidebar visible. Below 800px use a labelled, initially closed modal drawer.
Close it on selection, outside dismissal, Escape or Close. Restore persistent navigation on widening and start closed on narrowing.
Dock the 15rem Facts panel only with at least 47rem available beside navigation.
Otherwise use a non-modal overlay with Close and leave the reader width intact.
Never replace the body or Edit with metadata at 600px.

Centre prose at a maximum of 42rem within the available width.
Let paths and unbroken text wrap anywhere. Keep grid and flex minimums shrinkable.
Wrap actions, labels and facts. Put wide tables, code, diffs and preformatted editor text in their own scroll regions.
The window must never scroll sideways.

---

## 13. Accessibility

Use named landmarks and native controls or accessible equivalents with visible labels, names, roles and states.
Keep keyboard focus visible as specified in §7. Underline links and distinguish selection from focus.
Contain focus in modal surfaces and return it to the opener on dismissal.
A non-modal panel returns focus on Close without trapping it.
After an intentional open, focus the new title or requested evidence. Start a new page at the top and a hit at the cited line.
Back restores the referring row and scroll position.
Keep focus in the field on validation failure. Never move focus for background updates.
Announce outcomes, result counts, conflicts and disconnection through status or alert regions without repeating every keystroke.
Give scrollable evidence a keyboard path and readable name. Provide a keyboard equivalent for every pointer action.

---

## 14. Content & voice

Use plain English, sentence case and specific verbs such as **Open library**, **Copy draft** and **Publish proposal**.
Keep authored text and filenames in their original language.
Use Library for the selected root, Page for governed text, Source for ungoverned material and Proposal for an unaccepted change.
Use Revision for an identified publication and History for the accepted record.
Show absolute local dates and times with an accessible time zone. Keep IDs and paths selectable in details and confirmation.
Prefer “This page changed. Compare your draft with the current revision.” to a raw bridge error.

---

## 15. Do's and Don'ts

**Do** put the answer, its source and any reason to pause together.
Keep the reader useful when the Side panel closes.
Test with long paths, mixed scripts and keyboard focus at the minimum size.

**Don't** use colour alone, show an empty list for a refusal, infer currency from a filename or let a pending action take over a later task.
Never present a local publication as a remote push.

---

## 16. Implementation stack

The NSH 0.8.1 shell hosts a pinned React and TypeScript reader in a WebView on Linux and macOS.
Use one in-process selected-library bridge. The native session owns selection, access and Save outcomes.
One window store owns admitted items, request state and drafts. Attach a CodeMirror 6 view to the draft's editor state.
Share style values with OpenKit Web. Keep window state, editing and publication specific to each host.
The native owners supply Browse, verification, range reads, Query, facts, history, rules, reverse links, import, refresh and confirmed publication as each capability becomes available.
Keep presentation in the shell. Never add a directory scan, second index, direct file write or alternate approval path to the view.

---

## 17. References

- [Product scope and desktop requirements](docs/specs/product.md)
- [Service, exposure and owner confirmation](docs/specs/service.md)
- [Retrieval, eligibility and Rules](docs/specs/search.md)
- [Storage, page profiles and recovery](docs/specs/storage.md)
- [Text History and confirmed integration](docs/specs/history.md)
- [Current NSH implementation and packaging](apps/omni-shell/README.md)
- [Reader component pin](apps/omni-shell/reader/PIN)
- OpenKit Web UI Design Guide, shared style values

---

## 18. Decision record

**D-003 · Why keep the authored text separate from formatted reading?** A rendered paragraph loses header syntax and spacing. Editing the source preserves unrelated bytes under the newline and attribution rules in §9.6.

**D-002 · Why one reading measure and line height?** A single paragraph can mix Chinese and English. The same scalable column and baseline keep both legible without guessing the language.

**D-001 · Why deep green on Paper and gold on Noir?** The marks supply identity. Their pale tones disappear against white, so Paper needs darker action ink and Noir can use the original gold.
