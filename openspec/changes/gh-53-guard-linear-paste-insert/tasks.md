## 1. Synthetic paste first

- [x] 1.1 In `extension/src/insert.ts`, add the synthetic paste offer (design D1): restore the captured selection, dispatch a `ClipboardEvent("paste")` whose `DataTransfer` holds only `text/plain`, and report it as handled when `defaultPrevented` is set or the control value or editor markup changed. Offer it only when the target owns focus and is outside a shadow root.
- [x] 1.2 Add the synchronous re-entrancy flag (D3). Make `onPaste` in `extension/src/content.ts` return immediately for the extension's own event, without `preventDefault` or `stopImmediatePropagation`.
- [x] 1.3 Route `insertText` through the synthetic offer before any extension insertion, so clean, scrubbed, and raw text all take the same path.

## 2. Linear fallbacks

- [x] 2.1 Use `execCommand("insertText")` only for text without a line break (D2)
- [x] 2.2 For multi-line text in a focused rich contenteditable, use `execCommand("insertHTML")` with lines escaped (`&`, `<`, `>`) and joined by `<br>` inside a pre-wrap span. Use the Range path if the command fails or the editor is plaintext-only.
- [x] 2.3 For multi-line text in a text control, use `insertWithValue` directly. It keeps the `maxlength`, caret, and `input` event behavior.
- [x] 2.4 Make `insertWithRange` insert a fragment with `<br>` between lines instead of one text node

## 3. Tests

- [x] 3.1 `extension/tests/insert.test.ts`:
  - a handled synthetic paste (listener calls `preventDefault`) inserts once and carries only the chosen `text/plain`
  - an unhandled synthetic paste falls back exactly once
  - a handler that inserts without `preventDefault` is not followed by a second insertion
  - no synthetic paste is dispatched when another element owns focus
  - multi-line text never calls `execCommand("insertText")`, and `insertHTML` input is escaped
  - single-line text uses `insertText`
  - multi-line text-control insertion honors `maxlength`
  - a Range fallback keeps line breaks as `<br>`
- [x] 3.2 `extension/tests/content.test.ts`: the extension's own synthetic paste is not scanned or cancelled, and the existing flow tests still pass (clean, auto, ask, raw, stale response, typing during scan)
- [x] 3.3 Run `make extension-test` and `make extension-typecheck`

## 4. Verification

- [x] 4.1 Build the unpacked extension (`make extension-build`). In system Chrome (headless Playwright), time extension insertion of 200 KB multi-line text into a contenteditable and a textarea, plus 400 KB and 800 KB into a contenteditable. Record the results in `verification.md`: under 200 ms at 200 KB, about 2× growth from 400 to 800 KB.
- [ ] 4.2 Check the default-site paste flow manually on ChatGPT, Claude, and Gemini with a large multi-line paste in ask and auto modes: the page stays responsive, the text appears once with its line breaks, and a clean long paste on ChatGPT still becomes an attachment. Record the results in `verification.md`.
- [x] 4.3 Run `make webapp-lint` and `make rust-fmt-check` (pre-commit gates), then `openspec validate gh-53-guard-linear-paste-insert --strict`
- [x] 4.4 Obtain an independent correctness review of the insertion change and resolve its findings
- [x] 4.5 Add a Chromium regression for rendered trailing blank lines and subsequent typing in a plaintext-only editor
