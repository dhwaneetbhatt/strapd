use clap::{Subcommand, ValueEnum};
use std::path::{Path, PathBuf};
use strapd_core::sanitize::{
    Categories, Category, Escape, Selection, pii, pii::Category as PiiCategory,
};

const PII_HELP: &str = "Sanitize personal identifiers locally. Select categories with flags (default: all PII). Pass TEXT or pipe stdin. See docs/usage.md for examples.";
const SECRETS_HELP: &str = "Sanitize secrets locally. Select categories with flags (default: all secrets). Pass TEXT or pipe stdin. See docs/usage.md for examples.";

#[derive(Subcommand, Debug)]
pub enum SanitizeOperation {
    /// Sanitize recognized secrets (alias: `redact`)
    #[command(aliases = ["redact"], long_about = SECRETS_HELP)]
    Secrets(SecretsArgs),
    /// Sanitize personal identifiers
    #[command(long_about = PII_HELP)]
    Pii(PiiArgs),
    /// Run all sanitization checks, including secrets and personal identifiers
    All(SanitizeInput),
}

pub enum ReversibleMode {
    Tokenize,
    Detokenize(Escape),
}

pub struct ReversibleArgs<'a> {
    pub text: Option<&'a str>,
    pub vault: &'a Path,
    pub selection: Selection,
    pub mode: ReversibleMode,
}

impl SanitizeOperation {
    pub fn reversible(&self) -> Option<ReversibleArgs<'_>> {
        let (input, selection) = match self {
            Self::Pii(args) => (
                &args.input,
                Selection {
                    secrets: Categories::NONE,
                    pii: args.categories(),
                },
            ),
            Self::Secrets(args) => (
                &args.input,
                Selection {
                    secrets: args.categories(),
                    pii: pii::Categories::NONE,
                },
            ),
            Self::All(input) => (input, Selection::ALL),
        };
        Some(ReversibleArgs {
            text: input.text.as_deref(),
            vault: input.vault.as_deref()?,
            selection,
            mode: if input.detokenize {
                ReversibleMode::Detokenize(input.escape.unwrap_or_default().escape())
            } else {
                ReversibleMode::Tokenize
            },
        })
    }
}

/// Encoding applied to values restored into a JSON string.
#[derive(Clone, Copy, Debug, Default, ValueEnum)]
pub enum EscapeArg {
    #[default]
    None,
    Json,
}

impl EscapeArg {
    pub fn escape(self) -> Escape {
        match self {
            Self::None => Escape::None,
            Self::Json => Escape::Json,
        }
    }
}

#[derive(clap::Args, Debug)]
pub struct SanitizeInput {
    /// Text to sanitize; otherwise read stdin
    pub text: Option<String>,
    /// Replace selected values with reversible tokens and save them in a vault
    #[arg(long, group = "reversible_mode", requires = "vault")]
    tokenize: bool,
    /// Restore selected tokens from a vault, streaming stdin
    #[arg(long, group = "reversible_mode", requires = "vault")]
    detokenize: bool,
    /// Vault file holding token values
    #[arg(long, value_name = "PATH", requires = "reversible_mode")]
    vault: Option<PathBuf>,
    /// Escape restored values for this context (default: none)
    #[arg(long, value_enum, requires = "detokenize", conflicts_with = "tokenize")]
    escape: Option<EscapeArg>,
}

#[derive(clap::Args, Debug)]
#[command(about = "Mask or pseudonymize personal identifiers offline")]
pub struct PiiArgs {
    #[command(flatten)]
    pub input: SanitizeInput,
    /// Select all categories (conflicts with individual category flags)
    #[arg(long, conflicts_with_all = ["ip_addresses", "emails", "phone_numbers", "payment_cards", "aadhaar", "pan"])]
    pub all: bool,
    /// Mask IPv4 and IPv6 addresses
    #[arg(long)]
    pub ip_addresses: bool,
    /// Mask common ASCII email addresses
    #[arg(long)]
    pub emails: bool,
    /// Mask international, formatted, or labelled phone numbers
    #[arg(long)]
    pub phone_numbers: bool,
    /// Mask payment card numbers
    #[arg(long)]
    pub payment_cards: bool,
    /// Mask Aadhaar numbers
    #[arg(long)]
    pub aadhaar: bool,
    /// Mask PAN numbers
    #[arg(long)]
    pub pan: bool,
    /// Use numbered placeholders, consistent within this run
    #[arg(long, short = 'p', conflicts_with = "reversible_mode")]
    pub pseudonymize: bool,
}

impl PiiArgs {
    pub fn categories(&self) -> strapd_core::sanitize::pii::Categories {
        let mut selected = pii::Categories::NONE;
        for (enabled, category) in [
            (self.ip_addresses, PiiCategory::IpAddresses),
            (self.emails, PiiCategory::Emails),
            (self.phone_numbers, PiiCategory::PhoneNumbers),
            (self.payment_cards, PiiCategory::PaymentCards),
            (self.aadhaar, PiiCategory::Aadhaar),
            (self.pan, PiiCategory::Pan),
        ] {
            if enabled {
                selected = selected.with(category);
            }
        }
        if self.all || selected == pii::Categories::NONE {
            pii::Categories::ALL
        } else {
            selected
        }
    }
}

#[derive(clap::Args, Debug)]
#[command(about = "Redact recognizable secrets from text locally")]
pub struct SecretsArgs {
    #[command(flatten)]
    pub input: SanitizeInput,

    /// Select all categories (cannot be combined with category flags)
    #[arg(long, conflicts_with_all = [
        "api_keys", "auth", "cookies", "databases", "crypto_keys", "passwords", "tokens", "signed_urls"
    ])]
    pub all: bool,

    /// Redact API keys
    #[arg(long = "api-keys", conflicts_with = "all")]
    pub api_keys: bool,

    /// Redact authorization credentials
    #[arg(long, conflicts_with = "all")]
    pub auth: bool,

    /// Redact cookie values
    #[arg(long, conflicts_with = "all")]
    pub cookies: bool,

    /// Redact database credentials
    #[arg(long, conflicts_with = "all")]
    pub databases: bool,

    /// Redact cryptographic key material
    #[arg(long = "crypto-keys", conflicts_with = "all")]
    pub crypto_keys: bool,

    /// Redact passwords and passphrases
    #[arg(long, conflicts_with = "all")]
    pub passwords: bool,

    /// Redact tokens
    #[arg(long, conflicts_with = "all")]
    pub tokens: bool,

    /// Redact signed URL credentials
    #[arg(long = "signed-urls", conflicts_with = "all")]
    pub signed_urls: bool,
}

impl SecretsArgs {
    pub fn categories(&self) -> Categories {
        let mut categories = Categories::NONE;
        for (enabled, category) in [
            (self.api_keys, Category::ApiKeys),
            (self.auth, Category::Auth),
            (self.cookies, Category::Cookies),
            (self.databases, Category::Databases),
            (self.crypto_keys, Category::CryptoKeys),
            (self.passwords, Category::Passwords),
            (self.tokens, Category::Tokens),
            (self.signed_urls, Category::SignedUrls),
        ] {
            if enabled {
                categories = categories.with(category);
            }
        }

        if self.all || categories == Categories::NONE {
            Categories::ALL
        } else {
            categories
        }
    }
}
