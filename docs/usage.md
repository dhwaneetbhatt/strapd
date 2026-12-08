# Usage

Use strapd in your terminal, in the WebApp, or as a library in your application. strapd processes data locally.

[CLI examples](#input-and-output) · [WebApp and Pipes](#webapp-and-pipes) · [Rust and browser bindings](#rust-and-browser-wasm-detection) · [Portable WASM](#portable-wasm-library)

Enter this command to convert text to uppercase.

```bash
strapd string uppercase "hello world"
# HELLO WORLD
```

Enter `strapd --help` to see the available tools. For help with JSON sampling, enter `strapd json sample --help`.

## Input and output

Enter text after the command or use `|` to take input from another command. Put quotes around text with spaces, JSON, and expressions.

If you give strapd both a text argument and input through `|`, it uses the text argument.

```bash
strapd string uppercase "hello world"
printf 'hello world' | strapd string uppercase
cat payload.json | strapd json beautify
```

Use `>` to save the output to a file. Use `|` to send the output to another command.

```bash
cat payload.json | strapd json beautify > formatted.json
strapd string lowercase "Hello World" | strapd string uppercase
```

By default, commands print only the result. `json sample --output json` also prints sampling statistics.

## Text, identifiers, and random values

Use these commands to change text, count words, or generate identifiers and random values.

```bash
strapd string lowercase "Hello World"
strapd string replace "hello world" --find world --replace strapd
strapd string trim --all "  spaced   words  "
strapd string slugify "Hello, World!"
strapd string count --words "one two three"
strapd string frequency --characters "banana"
strapd uuid v4
strapd uuid v7 3
strapd ulid 3
strapd random string 20 --digits --count 2
strapd random number --min 1 --max 10 --count 3
```

By default, random strings contain letters, digits, and symbols. Use category flags to select characters. With `--digits` alone, the string contains only digits. `string random` is an alias for `random string`.

### Compare two texts

`text diff` prints a unified diff in the same format as `diff -u` and `git diff`.

```bash
strapd text diff $'host: a\nport: 80\n' $'host: a\nport: 8080\n'
# --- a
# +++ b
# @@ -1,2 +1,2 @@
#  host: a
# -port: 80
# +port: 8080
```

Use `--from-file` and `--to-file` to compare two files. To read one side from another command, pipe the input to `text diff` and use `-` for that side.

```bash
strapd text diff --from-file old.yaml --to-file new.yaml
kubectl get cm app -o yaml | strapd text diff --from-file app.yaml -
```

`text diff` compares the input exactly as given. Trailing newlines and differences in `\r\n` line endings count.

- Use `-U 1` to show one line of context. The default is three lines.
- Use `--label old --label new` to set the header names.
- Use `-y` to show the two versions side by side. Set the width with `-W`. The default width is 130.

The colors follow Git. Red marks removed lines, and green marks added lines. A highlight marks the changed words within a line.

If you pipe the output or set `NO_COLOR`, strapd turns color off automatically. Use `--color always` to force color. Use `--color never` to turn it off.

The command exits with status 0 even when the texts differ. In scripts, use `--exit-code` to get 0 for identical texts, 1 for differences, and 2 for errors.

To compare a literal `-`, put it in a file. If other literal text starts with `-`, put `--` before the positional arguments. For example, enter `strapd text diff -- -x y`.

## Encoding and data formats

Use `base64`, `url`, or `hex` to encode or decode text. To encode a file as Base64 or hex, pipe the file to the command to keep its bytes. Use `printf` to pass text without an extra newline.

```bash
printf 'hello' | strapd base64 encode
strapd base64 decode aGVsbG8=
strapd url encode "a b"
strapd hex encode hello

cat payload.json | strapd json beautify
cat payload.json | strapd json minify
strapd json sort '{"z":1,"a":2}'
strapd json convert --to yaml '{"ready":true}'
strapd yaml convert --to json 'ready: true'
strapd xml beautify '<root><item>one</item></root>'
strapd xml convert --to json '<root><item>one</item></root>'
strapd sql beautify 'select id from users'
```

### Make large JSON easier to read

Use `json sample` to shorten JSON arrays before you read a response or send it to a large language model (LLM).

The command removes `null` items and empty arrays from arrays first. By default, it keeps up to three items in each array, including nested arrays.

```bash
cat payload.json | strapd json sample > sample.json
strapd json sample '[null,[],1,2]'
# [1,2]
strapd json sample --size 5 --seed 42 '[1,2,3,4,5,6,7]'
strapd json sample --output json '{"rows":[null,[],1,2,3,4],"note":null}'
```

Set the item limit with `--size`. Use `--seed` to choose a different repeatable sample.

The default seed is `0`. The same input and settings give the same output.

The command keeps object fields, even when their values are `null` or `[]`. Array items such as `0`, `false`, and `""` remain eligible for the sample. The sample can omit rare or necessary array items.

Keep the original data. Use the sample to inspect it.

Use `--output json` to include metadata.

- `data` contains the sample.
- `metadata.filtered` counts the `null` items and empty arrays that the command removes from the branches it keeps.
- `metadata.sampling` counts the items that the command skips and lists their array paths.

## Hashing, JWTs, and sanitization

Use `hash` to hash a message. Use `hmac` to create an HMAC with a key. Put the key before the message.

```bash
printf 'hello' | strapd hash sha256
strapd hmac sha256 dev-secret "hello"
```

Use `jwt` to read a JWT, verify its signature, or create a token. Set `TOKEN` to the token you want to read.

To sign or verify a JWT, set `JWT_SECRET` to your signing key. Pass `--secret-env JWT_SECRET` to the command.

```bash
strapd jwt decode "$TOKEN" --include-analysis
strapd jwt payload "$TOKEN" | strapd json beautify
strapd jwt verify "$TOKEN" --secret-env JWT_SECRET
strapd jwt sign '{"sub":"usr_123"}' --secret-env JWT_SECRET --algorithm HS256
```

### Hide secrets and personal information

Use `sanitize secrets` to hide credentials. Use `sanitize pii` to hide personal information (PII). Add category flags to limit which values the command hides.

```bash
cat application.log | strapd sanitize secrets
cat application.log | strapd sanitize secrets --api-keys --auth
cat application.log | strapd sanitize pii
cat application.log | strapd sanitize pii --emails --pan -p
strapd sanitize pii '{"card":4111111111111111,"phone":9876543210}'
strapd sanitize pii --emails 'Contact: dev@example.com'
# Contact: [REDACTED_EMAIL]
```

With no category flags, each command searches all categories in its scope. The PII categories are IP addresses, email addresses, phone numbers, payment cards, Aadhaar, and PAN.

Use `-p` to give repeated values the same numbered placeholder in one command. Each new command starts the numbering again.

Use `sanitize all` to run every supported sanitization check, including both secrets and PII.

The local rules test whether a value has the form of a phone number, payment card, or government ID. They can miss identifiers or hide ordinary text. Names and Unicode email addresses stay visible.

<details>
<summary>PII matching details and supported card ranges</summary>

Email addresses must use ASCII characters. If a local phone number has no separators, it needs a label such as `phone` or `mobile`. A number with an international prefix or common digit groups can match without a label. IP ports and CIDR suffixes stay visible.

The Aadhaar rule uses a Verhoeff checksum. The PAN rule tests the format. Labels such as `aadhaar`, `pan`, and `card_number` can also hide plausible mistyped values. A label such as `card_status` leaves this fallback inactive.

An unlabeled card number must pass Luhn and match a prefix and digit count in the table. These rules test the number locally for plausibility. Labels such as `card`, `card_number`, and `payment_card` can also match plausible 13–19 digit numbers regardless of issuer or checksum.

The rules accept numbers without separators and groups of four digits with consistent spaces or hyphens. They also accept Amex `4-6-5` and Diners `4-6-4` groups.

| Card       | Prefix              | Digits     |
| ---------- | ------------------- | ---------- |
| Visa       | 4                   | 13, 16, 19 |
| Mastercard | 51–55, 2221–2720    | 16         |
| Amex       | 34, 37              | 15         |
| Discover   | 6011, 65, 644–649   | 16, 19     |
| RuPay      | 60, 65, 81, 82, 508 | 16         |
| Diners     | 300–305, 36, 38, 39 | 14         |
| JCB        | 3528–3589           | 16         |

Partially masked Aadhaar values stay unchanged. For numbered placeholders, strapd ignores letter case in email domains. The part before `@` must match exactly.

</details>

### Reversible redaction

Use `--tokenize` with `sanitize pii`, `sanitize secrets`, or `sanitize all`. The command replaces detected values with tokens such as `[PASSWORD_1]`. It saves the original values in a vault file.

Use `--detokenize` with the scope you want to restore. With neither mode flag, the commands use one-way sanitization.

```bash
strapd sanitize all --tokenize --vault app.vault < application.properties > safe.properties
strapd sanitize all --detokenize --vault app.vault < answer.txt
```

`pii` and `secrets` accept the same category flags in both modes. With `--all` or no category flags, each command selects all categories in its scope. `sanitize all` always selects all supported categories.

`--tokenize` reads all the input. If the vault file is missing, the command starts with an empty vault. The command saves the vault before it prints the tokens.

```bash
strapd sanitize secrets --tokenize --passwords --vault app.vault < application.log
strapd sanitize pii --tokenize --emails --vault app.vault 'Contact: dev@example.com'
```

The restore scope can be narrower than the tokenize scope. Tokens outside the restore scope stay unchanged.

```bash
strapd sanitize pii --detokenize --emails --vault app.vault 'Contact: [EMAIL_1]; password=[PASSWORD_1]'
```

The commands keep the original trailing newlines and add none. A round trip can restore the original file byte for byte.

```bash
strapd sanitize all --detokenize --vault app.vault < safe.properties > restored.properties
cmp application.properties restored.properties
```

`--detokenize` reads standard input in chunks. After each read, it writes and flushes the restored text. If a token spans two writes, the command prints the text before the token immediately. It holds the partial token until it is complete. Invalid UTF-8 input causes the error `Input is not valid UTF-8`.

#### Vault files

The vault is a binary file. It stores the original values for tokens from `--tokenize`. The command writes the file atomically. If two processes write to the same vault, the last write takes effect.

On Unix, the command creates vault files with owner-only permissions (`0600`). If other users can access the file, both modes refuse to read it and ask you to run `chmod 600 <PATH>`.

Keep the vault in a directory you control. Use an existing vault with `--detokenize`. If the vault is missing, the command reports `Vault file not found: <PATH>`.

On Windows, the CLI sets an owner-only access control list (ACL) on the vault. Parent directory permissions stay separate. The CLI refuses a vault with shared or unverifiable permissions.

Use a filesystem that supports Windows ACLs.

If tokenization reports `Vault capacity exceeded`, the existing vault stays unchanged. The command prints no tokens.

The vault holds the original values in plain text. Anyone who has the vault can restore its tokens. The tokens reveal each value's category and which values repeat.

Keep the vault out of source control, backups you do not control, and shared machines. Use the vault that produced the tokens. A different vault can map the same token to a different value.

#### Security notes

Tokenization protects text in transit. The vault still holds plain text. Local detection rules can miss values or hide ordinary text. Masking with `sanitize secrets` and `sanitize pii` is irreversible.

A model can reuse a token in a command, URL, or header. Restoration replaces only complete tokens that exist in the vault. Other text stays unchanged.

- Give each tenant, project, or conversation its own vault. Use that vault to restore its tokens.
- Restore secrets into file writes you choose. Keep restored secrets out of commands, links, and headers you did not choose.
- Before you run or send restored text, read it.

#### Gateway integration

`strapd-gateway` runs Claude Code and Codex through a loopback proxy on macOS and Linux. The gateway replaces detected secrets and PII with tokens in text sent to the model. It restores the values in model replies and tool calls.

At non-alphanumeric boundaries, the gateway can replace a known value of at least eight bytes even without a label.

Use `run` to start the client through the gateway. For a manual Claude Code session, start the gateway with `serve`. Set `ANTHROPIC_BASE_URL` to the URL that `serve` prints. Keep that URL private because its path gives access to the gateway.

```bash
strapd-gateway run -- claude
strapd-gateway run -- codex
strapd-gateway serve --provider claude
```

Each client uses its existing login. For Claude Code, the gateway uses the configured Anthropic endpoint. The Codex login selects the OpenAI Responses endpoint. The gateway uses HTTP/SSE for Codex and disables request compression.

With `run -- codex`, the gateway selects a private temporary profile. Use flags such as `--model` for one run. Put persistent Codex settings in your regular Codex config. The gateway rejects flags such as `--config`, `--profile`, and `--remote`.

The gateway checks Codex policy before it starts the client. If that policy can override the gateway route, `run` stops.

Gateway and client errors go to standard error. The terminal shows them by default.

To save the errors to a file, run this command. Standard output stays on the terminal.

```bash
strapd-gateway run -- codex 2>strapd-gateway.log
```

The gateway logs error messages and HTTP status codes. Client diagnostics can contain restored values. Keep the log private.

Claude Code can send images, binary documents, and attachment URLs to the provider without redaction. A signed URL can contain credentials. The gateway writes a warning to standard error the first time it detects one of these attachments. To scan document text, paste it into the prompt. The gateway rejects image and file inputs from Codex.

The gateway keeps signed thinking, encrypted reasoning, protocol IDs, and tool definitions unchanged. New protocol formats can need separate support. If a label and its value are in different fields, detection can miss the value. When the gateway learns a value, it searches cached strings again. This can change the prefix that the model provider uses for prompt caching.

Local client history, command output, and files can contain restored values. The client's tool permissions control where these values go.

The gateway keeps one vault per session. It encrypts append-only vault files with a key from macOS Keychain or Linux Secret Service. If the keystore is unavailable, the gateway reports that it will keep vaults in memory. The encrypted files are private to the current user.

The gateway requires a session ID for each model request. If your client never sends a session ID, add `--without-session-id` to `run` or `serve`. In this mode, `run` uses the project vault and `serve` uses an in-memory vault.

- macOS stores the files in `~/Library/Application Support/strapd-gateway/sessions`. The installation key is in Keychain under service `strapd-gateway`, account `install-key`.
- Linux stores the files in `$XDG_STATE_HOME/strapd-gateway/sessions` or `~/.local/state/strapd-gateway/sessions`.

The gateway disables core dumps. On Linux, it reports when it cannot lock memory.

Use disk and swap encryption to protect plain text in client files and swap.

Before you remove a vault, stop the gateway that owns the session.

- Use `strapd-gateway sessions prune` to remove unlocked vaults after seven days of inactivity.
- Use `strapd-gateway sessions rm <session-id>` to remove one vault. For a Codex vault, add `--provider codex`.
- To remove a project vault, use `strapd-gateway sessions rm --project <directory>`.

If the gateway crashes before it flushes the vault, it can lose the latest records.

#### Embedding the portable WASM library

The standalone vault state is plain text. The host must protect it in storage and in transit. The state format provides no authentication.

Keep one vault per conversation or tenant. Pass its returned state to the next call.

For streaming, keep one `detokenize` carry per block. Append the final carry at the end of the block. Use JSON escaping for JSON string content. If the carry is empty and the chunk has no token prefix, pass the chunk through unchanged.

## Time, calculation, units, and clipboard

- Use `time` to read or convert Unix timestamps.
- Use `calc` to evaluate a math expression.
- Use `convert` to convert units.
- `copy` sends text to the system clipboard. `paste` reads text from the clipboard.

```bash
strapd time now
strapd time now --millis
strapd time from 1700000000 --format iso
strapd calc '2 * (3 + 4)'
strapd convert '10 km to mi'
strapd convert '10 km to mi' --precision 2
strapd copy "hello"
strapd paste | strapd string uppercase
```

## WebApp and Pipes

Open the [WebApp](https://dhwaneetbhatt.com/strapd/). Select a tool. Enter or paste your input.

The result appears in the output area. JSON Sample shows counts of removed and skipped items beside the sample.

Use Pipes to pass text from one tool to the next. This example converts text to lowercase, then encodes it as Base64.

1. Open **Pipes**. Create a pipe.
2. Add **Case Converter**. Set **Output case** to **Lowercase**.
3. Add **Base64**. Set its mode to **encode**.
4. Enter `Hello World`. Start the pipe.

The result is `aGVsbG8gd29ybGQ=`.

**Text Diff** compares the **Original** and **Changed** texts. Red marks removed lines, and green marks added lines. Changed words have a stronger highlight. Text Diff takes two inputs, so use it on its own outside Pipes.

Select the unified or split view. Set the number of context lines. Use the patch option to copy the result as a patch.

Each step passes its output to the next step. Generator tools can start a pipe without input. JSON Sample passes only the sample to the next step.

Saved pipes stay in the current browser profile. Exports contain only the steps and settings.

Before you clear browser data or move to a different browser, export your pipes.

## Browser extension: strapd guard

`strapd guard` removes secrets and personal information from text before it reaches AI chat sites. The extension processes text locally in Chrome.

## Rust and browser WASM detection

In Rust, use `detect` to find personal information and keep the text unchanged.

```rust
use strapd_core::sanitize::pii::{detect, Categories};

let text = "Contact: dev@example.com";
for found in detect(text, Categories::ALL) {
    println!("{}", &text[found.range]);
}
// dev@example.com
```

Each match has a `category` and a `range`. The range uses **UTF-8 byte offsets**, with an inclusive start and an exclusive end. The function returns non-overlapping matches in input order.

Build the browser bindings with `make wasm-build`. Load the package in your application. Call `detect_pii(text, bits)`.

```javascript
import * as wasm from "./wasm/strapd_wasm.js";

const matches = wasm.detect_pii("Contact: dev@example.com", 2);
console.log(Array.from(matches));
// [2, 9, 24]
```

Each group of three numbers gives `[category, start, end]`. The byte offsets can differ from JavaScript string indexes.

To get a slice by byte offset, use a UTF-8 byte buffer. Keep the generated JavaScript files with the WASM file.

To select more than one category, add their bits.

| Category      | Bit |
| ------------- | --: |
| IP addresses  |   1 |
| Emails        |   2 |
| Phone numbers |   4 |
| Payment cards |   8 |
| Aadhaar       |  16 |
| PAN           |  32 |

For example, `3` selects IP addresses and email addresses. `63` selects all PII categories. `0` selects none.

The secret category mask uses separate bits. API keys use `1`, auth uses `2`, cookies use `4`, and databases use `8`. Crypto keys use `16`, passwords use `32`, tokens use `64`, and signed URLs use `128`. `255` selects all secret categories.

## Portable WASM library

The portable WASM library supports applications that use no JavaScript. It includes encoding, hashing, JSON sampling, PII sanitization, and reversible tokenization.

### Build the library

Enter these commands from the repository root.

```bash
make portable-wasm-setup
make portable-wasm-package
```

The build puts the files in `target/portable-wasm/`. The archive at `target/strapd-wasm.tar.gz` contains the same files.

| File                    | Use                                                                             |
| ----------------------- | ------------------------------------------------------------------------------- |
| `strapd.wasm`            | Core module for a runtime such as wazero. Use compatible bindings. |
| `strapd.component.wasm`  | Component for a runtime such as Wasmtime. |
| `tools.wit`              | Function names, inputs, and outputs. Use it to generate bindings. |
| `SHA256SUMS`             | Checksums for the other three files. |

Use `make portable-wasm-test` to test the library.

### Example: hide email addresses with Python

This example loads the component with the tested version of Wasmtime.

Create a Python environment. Install the Wasmtime version shown below.

```bash
python3 -m venv target/wasm-example
source target/wasm-example/bin/activate
python -m pip install wasmtime==50.0.1
```

Save the example as `mask.py` in the repository root. Enter `python mask.py`.

```python
import wasmtime
from wasmtime.component import Component, Linker

engine = wasmtime.Engine()
store = wasmtime.Store(engine)
store.set_wasi(wasmtime.WasiConfig())

module = Component.from_file(engine, "target/portable-wasm/strapd.component.wasm")
linker = Linker(engine)
linker.add_wasip2()
instance = linker.instantiate(store, module)

mask = instance.get_func(store, "sanitize-pii")
# 2 selects emails; False uses masking rather than numbered placeholders.
result = mask(store, "Contact: dev@example.com", 2, False)
try:
    print(result)
finally:
    mask.post_return(store)

# Contact: [REDACTED_EMAIL]
```

The package name is `strapd:tools@0.3.0`.

For other languages, generate bindings from `tools.wit` for world `tools`. Use a generator that supports your runtime and the types in the [function reference](../crates/wasm-portable/wit/tools.wit).

### Inputs and results

- Base64 and hex use byte arrays. Decoding keeps the original binary data. For example, `base64-decode("/w==")` returns the byte `255`.
- `detect-pii` returns `{category, start, end}` records. Offsets count UTF-8 bytes. Use the [PII category bits](#rust-and-browser-wasm-detection). Secret sanitization uses its own category mask.
- `tokenize` takes a list of texts, the previous state, and the secret and PII category masks. It returns the tokenized texts and updated state. Pass that state to the next call to keep the token assignments. Empty state means an empty vault. Invalid state causes an error. If you pass more than one text in a call, they share the cost of loading the state.
- `detokenize` takes a carry, one chunk, the state, both category masks, and an escape mode (`none` or `json`). It returns the restored text and the next carry. Pass the carry to the next call. At the end of the stream, append the final carry. Token lookup reads only the vault entry for that token. Larger vaults take more time to copy across the WASM boundary.
- `json-sample` returns the sample and counts of removed and skipped items. The seed is a 64-bit unsigned integer.
- `text-diff` returns groups of lines called hunks. Each line has a kind (`context`, `removed`, or `added`), line numbers, and segments that identify the changed words. The result contains only changes and their context, which keeps the result small for large inputs. `text-diff-unified` returns the same diff as patch text. If the context value is larger than either text, the output includes the whole text.
- Functions that can fail return a result or an error message. For example, invalid Base64 causes an error.
- The UUID and ULID functions return text with one identifier per line. Generation counts must be between 1 and 1024. Random number and random string functions return lists.
- The random string function takes a list of character types (`lowercase`, `uppercase`, `digits`, `symbols`) and an optional custom set. In the library, you must select the types or give a custom set.
- The library uses **UTC** for timestamps. The WebApp uses the browser's local time zone.

<details>
<summary>Embedding in another runtime</summary>

Use `strapd.wasm` with a WASI Preview 1 core runtime. Use `strapd.component.wasm` with a component runtime.

The core file includes WIT metadata. You still need bindings to call its functions. The browser uses a separate wasm-bindgen package with JavaScript.

Provide secure randomness and real wall and monotonic clocks. For wazero, register `wasi_snapshot_preview1`. Set `WithRandSource(crypto/rand.Reader)`, `WithSysWalltime()`, and `WithSysNanotime()` on the module.

Runtime defaults can use fixed random values or fixed clocks. UUID generation needs randomness. JWT expiry needs a real clock. The tools can operate without filesystem access, network access, or inherited environment variables.

Use generated bindings to manage WASM memory. For low-level Canonical ABI calls, copy the return values first. Then call the generated post-return cleanup exactly once.

Low-level Canonical ABI calls transfer the inputs to the guest. The Python example calls `post_return` to release the return values. Strings must use valid UTF-8.

Use byte arrays for binary data.

Make one call at a time on each instance. Use separate instances for parallel calls. If input is untrusted, set limits for memory and execution time. If a runtime failure causes a trap, discard the instance.

An input error uses WIT `result<T, string>`. You can continue to use the same instance after this error.

Keep signed and unsigned 64-bit values exact, including timestamps and sampling seeds.

Conversion to floating-point numbers can lose precision. JWT and unit conversion results use the core text or JSON formats. Unit discovery returns records. Timestamp format, JWT algorithm, and unit category use the enum values in `tools.wit`.

The WIT interface version and the strapd release version are separate. A breaking change needs a new minor version before 1.0 or a new major version after 1.0.

If you use a newer interface version, generate the bindings again. Depend only on the public interface. Before you use the bindings in production, make sure that the generator handles UTF-8, WASI setup, errors, and cleanup.

</details>
