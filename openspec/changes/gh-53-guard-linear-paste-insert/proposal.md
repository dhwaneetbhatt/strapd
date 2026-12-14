## Why

Pasting large multi-line text on a protected site freezes the page (#53). The extension cancels every protected paste and re-inserts it with `document.execCommand("insertText")`. Chrome runs one editing command per line break, so the insert time grows with the square of the line count. It blocks the page's main thread: in Chrome, a 200 KB paste took 1.7 s into a contenteditable and 5.1 s into a textarea, and an 800 KB paste took 97 s. The WASM scan is linear (25–60 ms per MB per call). It runs in the service worker and does not cause the freeze.

## What Changes

- Hand the chosen text (clean, scrubbed, or raw) to the site's own paste handling. Dispatch a synthetic `paste` event that carries the text, so rich editors insert it in one transaction. Site paste behavior such as ChatGPT turning a long paste into an attachment then still applies.
- When the site does not handle that event, insert with a path whose cost is linear in the text size:
  - contenteditable: `insertHTML` with escaped lines joined by `<br>`.
  - text controls: the existing value-setter path.
- Keep `execCommand("insertText")` only for text with no line break. There it is linear and keeps native undo.
- The content script ignores its own synthetic paste event. The event is never scanned or intercepted twice.
- Record the measured analysis of the remaining extension overhead in the design. Each scan-side cost was measured and deferred, with a reason, because none of them blocks the page.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `browser-extension-paste-intercept`: insertion requirements change. Paste insertion goes through the site's paste handling first, falls back to linear-time insertion, and must keep a large multi-line paste from blocking the page.

## Impact

- `extension/src/insert.ts`: new insertion order: synthetic paste, then linear fallbacks.
- `extension/src/content.ts`: the paste listener skips the extension's own synthetic event.
- `extension/tests/insert.test.ts`, `extension/tests/content.test.ts`: new and updated cases.
- No Rust, WASM, manifest, permission, or message-contract changes. CLI, WebApp, and Pipes are unaffected.
