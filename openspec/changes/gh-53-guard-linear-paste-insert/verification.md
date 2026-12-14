## Chrome insertion timings

Playwright loaded the unpacked build into system Chrome 158.0.8127.108 in headless mode and exercised the real scanner and interceptor on the extension's test page. Each case used eight pastes into an empty editor. The ASCII payload used 70-byte lines with literal `<tag>` and `&` text. All 32 runs reproduced the payload exactly, including line breaks, and fired an `input` event.

| Editor | Payload | Median from paste offer to input | Median from original paste to input |
|---|---:|---:|---:|
| Textarea | 200 KB | 0.6 ms | 4.8 ms |
| Contenteditable | 200 KB | 13.9 ms | 18.6 ms |
| Contenteditable | 400 KB | 27.5 ms | 35.4 ms |
| Contenteditable | 800 KB | 55.3 ms | 71.3 ms |

Both 200 KB cases took less than 200 ms. Doubling the rich-editor payload from 400 KB to 800 KB took 2.01× as long.

## Live default sites

Headed Chrome used a fresh, signed-out profile with the unpacked extension loaded. Playwright dispatched a paste event with dummy text into each available live composer and used a browser-generated Enter keypress to accept Guard's ask-mode review. No prompt was submitted.

| Site | Result |
|---|---|
| ChatGPT | The signed-out textarea inserted the chosen text once in ask and auto modes. All 2,900 lines matched in both runs, and neither run recorded a main-thread task of 50 ms or more during the paste. A clean 208 KB paste stayed inline in the signed-out textarea. The signed-in attachment flow remains unverified. |
| Claude | The site redirected to sign-in before exposing a composer. Ask and auto remain unverified. |
| Gemini | The site handled one offer containing the full redacted text in both modes. At 20.5 KB, the 290 rendered paragraphs matched the source lines exactly. At 208 KB, the site kept 453 paragraphs, with the last one truncated. With Guard paused, Gemini produced the same output from an identical payload. Chrome recorded tasks over 50 ms during some Gemini runs with Guard both active and paused. |

Task 4.2 remains open for the signed-in Claude composer and ChatGPT's long-paste attachment flow. The signed-out Gemini composer truncates the 208 KB payload in the site's own paste path.

## Follow-up on the reported ChatGPT delay

The production build classified the local 21 KB Markdown sample as clean. In ten direct worker calls the scan took 1.1–2.3 ms. In auto mode on a network-blocked fixture, the first rich-editor paste produced an input event in 81 ms. After forcibly stopping the extension service worker in a separate Chrome run, the next auto-mode paste reached the editor in 80 ms for contenteditable and 10 ms for a textarea. The production content script intercepted the paste in both cases.

A generated payload with the same line lengths reached the signed-out ChatGPT textarea in 26 ms in auto mode. The original Markdown stayed local. These checks did not reproduce the reported delay. The signed-in composer and its attachment path still need a timing trace from the affected browser.

## Independent review

The review found four edge cases. The implementation now normalizes text-control line endings before applying `maxlength`, restores the original selection if an unhandled listener moves it, detects markup-only inserts, and preserves indentation in rich editors and trailing breaks in plaintext-only editors. The re-review confirmed the fixes.

PR review identified a gap in the plaintext-only test. In Chromium, pasting `last\n\n` initially rendered two lines. With the terminal placeholder break, the same paste renders three lines, and the next keystroke appears on the third line. The Playwright regression checks both behaviors.
