## Context

See proposal.md (Why). The paste path today:

1. `content.ts` cancels the trusted paste synchronously. It has to: the scan is asynchronous, and the decision to cancel cannot wait for its result.
2. It sends the text to the service worker. The worker runs three WASM calls and replies.
3. `insert.ts` re-inserts the clean, scrubbed, or raw text. When the target owns focus and is outside a shadow root, it uses `execCommand("insertText")`. Otherwise it uses a value-setter or Range fallback.

Every protected paste takes step 3, including clean ones. The page never sees a paste event, so site paste behavior is bypassed. One example is ChatGPT turning a long paste into a file attachment.

## Overhead analysis

All numbers were measured on this machine:

- WASM: release `strapd-wasm` under Node.
- DOM: system Chrome (headless).
- Multi-line input: about 70-byte lines.

| # | Overhead | Runs on | Measured | Blocks page | Decision |
|---|---|---|---|---|---|
| 1 | `execCommand("insertText")` with line breaks. One editing command per line, so cost grows with the square of the line count. | Page main thread | 200 KB: 1.7 s contenteditable, 5.1 s textarea. 800 KB: 97 s contenteditable (pre-wrap). Same 200 KB on one line: 16 ms. | Yes | **Remove** (this change) |
| 2 | Clean pastes re-inserted by the extension instead of the site, which bypasses site paste handlers. | Page main thread | Same cost as #1 for every protected paste | Yes | **Remove** (this change): synthetic paste first |
| 3 | PII scanned twice: `detect_pii`, then `sanitize_pii`, each a full scan and resolve. | Service worker | About 30–35 ms per MB per extra pass | No | Removable; **defer** |
| 4 | Secret counts recomputed in JS: 16 `indexOf` passes, plus a full re-sanitize in `countConsumedPlaceholders` when input already contains markers. | Service worker | About 2 ms per MB, plus about 35 ms per MB with markers | No | Removable; **defer** together with #3 |
| 5 | Each WASM call copies the whole string into and out of WASM memory: three calls, so three UTF-16→UTF-8 round trips. | Service worker | About 9 ms per MB per call | No | Removed by #3 |
| 6 | The full toolkit WASM (56 exports) ships for 3 guard exports. | Worker cold start, package size | 750 KB (295 KB gz). A guard-only build is 207 KB (89 KB gz). Compile time is about 1 ms either way (lazy tier). | No | Removable; **defer** |
| 7 | `runtime.sendMessage` serializes the text in, and the scrubbed text out. | Both | About 8 ms per MB | Partly (serialization) | **Keep**. Inherent to scanning off the page thread. |
| 8 | `readText` (`textContent`) runs twice per paste to detect edits made during the scan. | Page main thread | Linear; a few ms on very large editors | Negligible | **Keep**. It is what makes "Typing during a pending scan" correct. |

Why #3–#6 are deferred, not dropped:

- **#3–#5**: The fix is one core operation that returns the scrubbed text plus per-category counts from the resolved spans. That operation is a new browser export, so it requires a typed portable export and artifact contract tests. It also changes how the Proof counter counts consumed placeholders, a spec change in its own right. It saves about 30–50% of worker time that never blocks the page.
- **#6**: Needs a dedicated wasm crate (or feature-gated exports) and Makefile and `build.mjs` packaging changes. That is a packaging change, not a responsiveness fix.

Rejected outright: **scan in the content script**. This would let clean pastes go native without any round trip. It needs WASM in every frame (`all_frames`), and the bytes would have to be either listed in `web_accessible_resources` (fingerprintable) or inlined into `content.js`. It would also move 25–60 ms per MB of scan work onto the page thread. After #1 and #2 are fixed, the round trip costs latency, not responsiveness.

## Goals / Non-Goals

**Goals:**
- Inserting text never costs more than linear time on the page thread.
- Site paste handlers see the chosen text, never the original dirty text.

**Non-Goals:**
- Reducing service-worker scan time (#3–#6).
- Changing the scan request or response contract, or Proof counter semantics.

## Decisions

### D1: Synthetic `paste` first, decided by `defaultPrevented` or a text change

Dispatch `new ClipboardEvent("paste", { clipboardData, bubbles: true, cancelable: true, composed: true })` on the target. `clipboardData` is a fresh `DataTransfer` holding only `text/plain`. The ProseMirror editors (ChatGPT, Claude) and the Quill-style editor (Gemini) read `event.clipboardData` in JavaScript and call `preventDefault()`. They do not check `isTrusted`.

An untrusted paste has no browser default action. So an unhandled event inserts nothing, and the fallback can run safely. The page counts as having handled the event when `defaultPrevented` is set, or when the control value or editable markup changed during the synchronous dispatch. The markup comparison detects structural line breaks without forcing layout.

Restore the captured selection before dispatch, using the existing snapshot logic, so the editor inserts at the original caret.

*Alternative considered*: always use the fallback. Rejected: it would keep bypassing site paste features and the editor's own paste normalization.

### D2: Linear fallbacks, chosen by line breaks

- **Text without a line break**: keep `execCommand("insertText")`. It measured linear (about 16 ms for 200 KB) and keeps native undo.
- **Multi-line text, rich contenteditable**: `execCommand("insertHTML")` with lines HTML-escaped (`&`, `<`, `>`) and joined by `<br>`. A pre-wrap span keeps indentation. It is one native editing command, so undo and native `beforeinput`/`input` events are kept. Use the Range fallback in plaintext-only editors, where Chrome's HTML command can add or drop trailing line breaks.
- **Multi-line text, textarea or input**: the existing value-setter path (`insertWithValue`). That is `setRangeText`-equivalent at about 20 ms for 200 KB, honors `maxlength`, and dispatches `input`. The cost is that native undo is lost for multi-line text-control pastes. On the default sites that path is reached only when the page ignores the synthetic paste.
- **Target not focused, or inside a shadow root**: the existing target-bound fallbacks, unchanged. `insertWithRange` builds a fragment with `<br>` between lines instead of one text node, so line structure survives in non-`pre` editors (measured 31 ms for 200 KB).

*Alternatives considered*:
- Making the editor `white-space: pre-wrap` and calling `insertText`: still quadratic (4.0 s for 200 KB).
- A per-line `insertText` loop: the same quadratic cost.

### D3: Re-entrancy guard is a synchronous flag

`dispatchEvent` runs synchronously. A module-level `dispatchingSyntheticPaste` flag set around the dispatch lets `onPaste` return immediately for the extension's own event. This is simpler than tagging events, and it cannot be spoofed by page events, because page code cannot run inside our synchronous dispatch window except as a listener of that same event.

## Risks / Trade-offs

- [An editor handles the paste asynchronously without `preventDefault`, so text is inserted twice] → Mainstream editors call `preventDefault` synchronously because they must suppress the native paste. Fixture tests cover the handled and unhandled paths.
- [A site rejects untrusted paste events] → The text is unchanged after dispatch, so the linear fallback inserts it.
- [Native undo is lost for multi-line text-control fallback pastes] → Accepted. The alternative is a freeze. `insertText` keeps undo for single-line text, and `insertHTML` keeps it for contenteditable.
- [Other extensions' paste listeners now see the synthetic event] → It carries only the chosen text, which is what the user decided to paste.
- [Performance scenarios are not covered by jsdom] → A Chrome verification script (headless Playwright, system Chrome) records timings for 200 KB and 400–800 KB in `verification.md`.

## Migration Plan

This is extension-only and needs no data or settings migration. To roll back, revert `insert.ts` and `content.ts`.
