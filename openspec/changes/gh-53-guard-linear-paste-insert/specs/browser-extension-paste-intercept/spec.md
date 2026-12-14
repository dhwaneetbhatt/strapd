## ADDED Requirements

### Requirement: Site paste handling receives the chosen text

When the target owns focus and is not inside a shadow root, the content script SHALL first offer the chosen text (clean, scrubbed, or raw) to the page as one synthetic `paste` event on the target. The event's clipboard data SHALL contain only that text as `text/plain`. The page SHALL count as having handled the event when the event's default was prevented or the target's value or editable markup changed during dispatch. Only an unhandled event SHALL fall through to extension insertion, so the text is inserted exactly once. The content script SHALL NOT scan, cancel, or re-dispatch its own synthetic paste event.

#### Scenario: Rich editor handles the paste
- **WHEN** the scrubbed text is inserted into a focused editor whose paste handler prevents the default
- **THEN** the editor receives one paste event whose `text/plain` data is the scrubbed text and the extension performs no further insertion

#### Scenario: Page ignores the paste
- **WHEN** no page listener handles the synthetic paste event
- **THEN** the extension inserts the text itself exactly once

#### Scenario: Own synthetic paste is not intercepted
- **WHEN** the content script dispatches its synthetic paste event
- **THEN** that event is not scanned, cancelled, or counted as a new paste

#### Scenario: Synthetic paste carries only the chosen text
- **WHEN** a dirty paste is scrubbed and offered to the page
- **THEN** the synthetic paste event's clipboard data holds only the scrubbed text as `text/plain` and no other clipboard type

### Requirement: Large pastes do not block the page

The time to insert pasted text SHALL grow linearly with its length, whatever the number of line breaks. Extension insertion SHALL NOT use a per-line native editing command for text that contains a line break. Text containing a line break SHALL keep its line structure when inserted.

#### Scenario: Large multi-line paste into a contenteditable editor
- **WHEN** 200 KB of multi-line text is inserted by the extension into a contenteditable editor in Chrome
- **THEN** insertion completes in under 200 ms and each source line break appears as a line break in the editor

#### Scenario: Large multi-line paste into a text control
- **WHEN** 200 KB of multi-line text is inserted by the extension into a textarea in Chrome
- **THEN** insertion completes in under 200 ms, the value contains the text's line breaks, and an `input` event is dispatched

#### Scenario: Doubling the paste size
- **WHEN** the multi-line paste size doubles from 400 KB to 800 KB
- **THEN** extension insertion time grows by roughly 2×, not 4×

## MODIFIED Requirements

### Requirement: Paste insertion preserves editor state

The content script SHALL compare the editor state captured before a scan with its state at insertion. When the text changed, it SHALL insert at the current caret without restoring the stale selection. Selection capture, restoration, synthetic paste dispatch, and fallback insertion SHALL use the editor's root selection or composed ranges and SHALL NOT use a selection outside the target. Synthetic paste dispatch and native insertion SHALL run only when the target owns focus. Otherwise a target-bound fallback SHALL insert into the target and leave other focused editors unchanged. The native `insertText` command SHALL be used only for text without a line break, so that native undo is kept where it costs linear time. Insertion into text controls SHALL honor `maxlength` and native caret semantics.

#### Scenario: Typing during a pending scan
- **WHEN** the user types into the editor before a pending scan response arrives
- **THEN** insertion uses the current editor text and caret instead of overwriting the typed text

#### Scenario: Limited-length text control
- **WHEN** redacted or raw text is inserted into a text control with `maxlength`
- **THEN** the inserted value is truncated to the control's limit and the caret is placed after the inserted text

#### Scenario: Selection outside a shadow-root editor
- **WHEN** the captured selection belongs to a document node outside a shadow-root editor
- **THEN** insertion ignores that selection and appends into the shadow-root editor

#### Scenario: Focus owned by another editor
- **WHEN** insertion targets one editor while another editor owns focus
- **THEN** no synthetic paste is dispatched, and a target-bound fallback inserts into the intended editor and leaves the focused editor unchanged

#### Scenario: Single-line text keeps native undo
- **WHEN** text without a line break is inserted by the extension into a focused editor
- **THEN** it is inserted with one native editing command so the browser's undo restores the previous content
