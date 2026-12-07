use crate::{
    args::sanitize::{ReversibleArgs, ReversibleMode, SanitizeOperation},
    handlers::{CommandResult, text_result},
    input::{require_piped_input, required_text},
    vault,
};
use std::{
    borrow::Cow,
    io::{self, Read, Write},
    path::Path,
};
use strapd_core::sanitize::{self, Escape, Restorer, Selection, Vault, VaultView, pii, secrets};

pub fn handle(operation: &SanitizeOperation) -> CommandResult {
    if let Some(args) = operation.reversible() {
        return match args.mode {
            ReversibleMode::Tokenize => tokenize(&args),
            ReversibleMode::Detokenize(escape) => {
                let input = required_text(args.text, "text")?;
                text_result(restore_text(&args, &input, escape)?.into_owned())
            }
        };
    }
    match operation {
        SanitizeOperation::Secrets(args) => {
            let input = required_text(args.input.text.as_deref(), "text")?;
            text_result(secrets(&input, args.categories()).into_owned())
        }
        SanitizeOperation::Pii(args) => {
            let input = required_text(args.input.text.as_deref(), "text")?;
            let mode = if args.pseudonymize {
                pii::Mode::Pseudonymize
            } else {
                pii::Mode::Mask
            };
            text_result(pii::sanitize(&input, args.categories(), mode).into_owned())
        }
        SanitizeOperation::All(args) => {
            let input = required_text(args.text.as_deref(), "text")?;
            text_result(sanitize::all(&input).into_owned())
        }
    }
}

/// Replace selected values with tokens, saving the vault before returning.
fn tokenize(args: &ReversibleArgs<'_>) -> CommandResult {
    let input = required_text(args.text, "text")?;
    let bytes = vault::load_or_empty(args.vault)?;
    let mut vault = Vault::from_bytes(&bytes)?;
    let output = strapd_core::sanitize::tokenize(&input, args.selection, &mut vault)?.into_owned();
    vault::save(args.vault, &vault.to_bytes()?)?;
    text_result(output)
}

/// Write byte-exact output, streaming restoration when input comes from stdin.
pub fn write_reversible(args: &ReversibleArgs<'_>) -> Result<(), String> {
    let stdout = io::stdout();
    let mut output = stdout.lock();
    match args.mode {
        ReversibleMode::Tokenize => write_and_flush(&mut output, &tokenize(args)?),
        ReversibleMode::Detokenize(escape) => {
            if let Some(text) = args.text {
                return write_and_flush(&mut output, restore_text(args, text, escape)?.as_bytes());
            }
            require_piped_input("text")?;
            stream(args.vault, args.selection, escape, &mut output)
        }
    }
}

fn restore_text<'a>(
    args: &ReversibleArgs<'_>,
    input: &'a str,
    escape: Escape,
) -> Result<Cow<'a, str>, String> {
    let bytes = vault::load(args.vault)?;
    let view = VaultView::new(&bytes)?;
    Ok(strapd_core::sanitize::detokenize(
        input,
        &view,
        args.selection,
        escape,
    ))
}

fn stream(
    path: &Path,
    selection: Selection,
    escape: Escape,
    output: &mut impl Write,
) -> Result<(), String> {
    let stdin = io::stdin();
    let mut input = stdin.lock();
    let mut restorer = Restorer::new(selection, escape);
    let mut buffer = [0u8; 64 * 1024];
    let mut read_chunk = |buffer: &mut [u8]| {
        input
            .read(buffer)
            .map_err(|error| format!("Failed to read text from stdin: {error}"))
    };
    // A piped tokenization saves the vault before it writes its first byte.
    let mut read = read_chunk(&mut buffer)?;
    let bytes = vault::load(path)?;
    let view = VaultView::new(&bytes)?;
    let mut pending = Vec::with_capacity(4);
    let mut decoded = String::new();
    let mut restored = String::new();

    while read != 0 {
        pending.extend_from_slice(&buffer[..read]);
        match std::str::from_utf8(&pending) {
            Ok(text) => {
                decoded.clear();
                decoded.push_str(text);
                pending.clear();
            }
            Err(error) => {
                if error.error_len().is_some() {
                    return Err("Input is not valid UTF-8".to_string());
                }
                let valid = error.valid_up_to();
                decoded.clear();
                decoded.push_str(std::str::from_utf8(&pending[..valid]).expect("validated prefix"));
                pending.drain(..valid);
            }
        }
        restored.clear();
        restorer.push(&view, &decoded, &mut restored);
        write_and_flush(output, restored.as_bytes())?;
        read = read_chunk(&mut buffer)?;
    }

    if !pending.is_empty() {
        return Err("Input is not valid UTF-8".to_string());
    }
    restored.clear();
    restorer.finish(&mut restored);
    write_and_flush(output, restored.as_bytes())
}

fn write_and_flush(output: &mut impl Write, bytes: &[u8]) -> Result<(), String> {
    output
        .write_all(bytes)
        .and_then(|()| output.flush())
        .map_err(|error| format!("Failed to write to stdout: {error}"))
}
