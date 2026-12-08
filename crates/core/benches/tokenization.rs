//! Native latency gates for reversible redaction (design D19).
//!
//! Fixtures mirror the spec requirement "Tokenization and restoration add
//! negligible measured latency": clean, markdown, mixed and mixed-unique text
//! at 64 KiB and 1 MiB, 4- and 16-byte deltas, and 10 / 1k / 10k vault entries.

use criterion::{BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use std::{hint::black_box, time::Duration};
use strapd_core::sanitize::{
    self, Categories, pii,
    tokenization::{
        Escape, Restorer, Selection, Vault, VaultView, detokenize, detokenize_chunk, tokenize,
    },
};

const CLEAN: &str = "The deployment pipeline rebuilds the service, runs migrations, and rotates logs nightly. Ünïcödé text — 東京 — stays intact.\n";
const MARKDOWN: &str = "- [x] See [the guide](https://docs.example/guide) and [RFC 9110](https://www.rfc-editor.org/rfc/rfc9110) [1].\n- [ ] TODO: update `config[\"key\"]` and arr[0] [Note] [PATCH] [API] [EMAIL] [AUTH]\n";
const MIXED: &[&str] = &[
    "2026-12-07T10:01:02Z INFO user alice@example.com logged in from 10.20.30.40\n",
    "spring.datasource.url=jdbc:postgresql://app:Sup3rS3cret@db.internal:5432/app\n",
    "spring.datasource.password=Sup3rS3cret\n",
    "openai.api.key=sk-proj-abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOP\n",
    "{\"name\":\"bob\",\"email\":\"bob@corp.io\",\"phone\":\"+91 98765 43210\",\"pan\":\"ABCPD1234E\"}\n",
    "session=eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.abc\n",
    "The quick brown fox jumps over the lazy dog while the build cache warms up nicely.\n",
    "The quick brown fox jumps over the lazy dog while the build cache warms up nicely.\n",
];

fn fixture(parts: &[&str], size: usize, unique: bool) -> String {
    let mut out = String::with_capacity(size + 256);
    let mut index = 0usize;
    while out.len() < size {
        let part = parts[index % parts.len()];
        if unique {
            out.push_str(
                &part
                    .replace("Sup3rS3cret", &format!("Sup3rS3cret{index}"))
                    .replace("alice@", &format!("alice{index}@")),
            );
        } else {
            out.push_str(part);
        }
        index += 1;
    }
    out
}

fn vault_for(text: &str) -> (Vault, Vec<u8>) {
    let mut vault = Vault::default();
    tokenize(text, Selection::ALL, &mut vault).unwrap();
    let bytes = vault.to_bytes().unwrap();
    (vault, bytes)
}

fn masking(c: &mut Criterion) {
    let mut group = c.benchmark_group("mask-vs-tokenize");
    group
        .sample_size(20)
        .warm_up_time(Duration::from_secs(1))
        .measurement_time(Duration::from_secs(2));
    for size in [64 << 10, 1 << 20] {
        for (name, text) in [
            ("clean", fixture(&[CLEAN], size, false)),
            ("markdown", fixture(&[MARKDOWN], size, false)),
            ("mixed", fixture(MIXED, size, false)),
            ("mixed-unique", fixture(MIXED, size, true)),
        ] {
            group.throughput(Throughput::Bytes(text.len() as u64));
            group.bench_function(BenchmarkId::new("mask", format!("{name}/{size}")), |b| {
                b.iter(|| {
                    let secrets = sanitize::secrets(black_box(&text), Categories::ALL);
                    pii::sanitize(&secrets, pii::Categories::ALL, pii::Mode::Mask).len()
                });
            });
            group.bench_function(
                BenchmarkId::new("tokenize-fresh", format!("{name}/{size}")),
                |b| {
                    b.iter(|| {
                        let mut vault = Vault::default();
                        tokenize(black_box(&text), Selection::ALL, &mut vault)
                            .unwrap()
                            .len()
                    });
                },
            );
            let (mut warm, _) = vault_for(&text);
            group.bench_function(
                BenchmarkId::new("tokenize-warm", format!("{name}/{size}")),
                |b| {
                    b.iter(|| {
                        tokenize(black_box(&text), Selection::ALL, &mut warm)
                            .unwrap()
                            .len()
                    });
                },
            );
        }
    }
    group.finish();
}

fn restoration(c: &mut Criterion) {
    let mut group = c.benchmark_group("detokenize");
    group
        .sample_size(20)
        .warm_up_time(Duration::from_secs(1))
        .measurement_time(Duration::from_secs(2));
    for size in [64 << 10, 1 << 20] {
        for (name, text) in [
            ("markdown", fixture(&[MARKDOWN], size, false)),
            ("mixed", fixture(MIXED, size, false)),
            ("mixed-unique", fixture(MIXED, size, true)),
        ] {
            let (vault, bytes) = vault_for(&text);
            let tokenized = tokenize(&text, Selection::ALL, &mut vault.clone())
                .unwrap()
                .into_owned();
            let view = VaultView::new(&bytes).unwrap();
            group.throughput(Throughput::Bytes(tokenized.len() as u64));
            group.bench_function(BenchmarkId::new("whole", format!("{name}/{size}")), |b| {
                b.iter(|| {
                    detokenize(black_box(&tokenized), &view, Selection::ALL, Escape::None).len()
                });
            });
            group.bench_function(
                BenchmarkId::new("whole-json", format!("{name}/{size}")),
                |b| {
                    b.iter(|| {
                        detokenize(black_box(&tokenized), &view, Selection::ALL, Escape::Json).len()
                    });
                },
            );
            group.bench_function(
                BenchmarkId::new("restorer-64k", format!("{name}/{size}")),
                |b| {
                    b.iter(|| {
                        let mut restorer = Restorer::new(Selection::ALL, Escape::None);
                        let mut output = String::with_capacity(tokenized.len());
                        let mut start = 0;
                        while start < tokenized.len() {
                            let mut end = (start + 65536).min(tokenized.len());
                            while !tokenized.is_char_boundary(end) {
                                end += 1;
                            }
                            restorer.push(&view, &tokenized[start..end], &mut output);
                            start = end;
                        }
                        restorer.finish(&mut output);
                        output.len()
                    });
                },
            );
        }
    }
    group.finish();
}

fn deltas(c: &mut Criterion) {
    let mut group = c.benchmark_group("restorer-delta");
    group
        .sample_size(30)
        .warm_up_time(Duration::from_secs(1))
        .measurement_time(Duration::from_secs(2));
    let mut vault = Vault::default();
    let stream = tokenize(&fixture(MIXED, 64 << 10, true), Selection::ALL, &mut vault)
        .unwrap()
        .into_owned()
        + &fixture(&[MARKDOWN], 16 << 10, false);
    let bytes = vault.to_bytes().unwrap();
    let view = VaultView::new(&bytes).unwrap();
    for delta in [4usize, 16, 64] {
        let pieces: Vec<&str> = {
            let mut pieces = Vec::new();
            let mut start = 0;
            while start < stream.len() {
                let mut end = (start + delta).min(stream.len());
                while !stream.is_char_boundary(end) {
                    end += 1;
                }
                pieces.push(&stream[start..end]);
                start = end;
            }
            pieces
        };
        group.throughput(Throughput::Elements(pieces.len() as u64));
        group.bench_function(BenchmarkId::from_parameter(delta), |b| {
            b.iter(|| {
                let mut restorer = Restorer::new(Selection::ALL, Escape::None);
                let mut output = String::with_capacity(256);
                for piece in &pieces {
                    restorer.push(&view, black_box(piece), &mut output);
                }
                restorer.finish(&mut output);
                output.len()
            });
        });
    }
    group.finish();
}

fn state(c: &mut Criterion) {
    let mut group = c.benchmark_group("vault-state");
    group
        .sample_size(50)
        .warm_up_time(Duration::from_secs(1))
        .measurement_time(Duration::from_secs(2));
    for entries in [10usize, 1000, 10000] {
        let text: String = (0..entries)
            .map(|i| format!("password=Secret{i}xyz\n"))
            .collect();
        let (vault, bytes) = vault_for(&text);
        group.bench_function(BenchmarkId::new("from-bytes", entries), |b| {
            b.iter(|| {
                Vault::from_bytes(black_box(&bytes))
                    .unwrap()
                    .to_bytes()
                    .unwrap()
                    .len()
            });
        });
        group.bench_function(BenchmarkId::new("to-bytes", entries), |b| {
            b.iter(|| vault.to_bytes().unwrap().len());
        });
        group.bench_function(BenchmarkId::new("view-token-chunk", entries), |b| {
            b.iter(|| {
                let view = VaultView::new(black_box(&bytes)).unwrap();
                detokenize_chunk(
                    "",
                    "hello [PASSWORD_7] x",
                    &view,
                    Selection::ALL,
                    Escape::Json,
                )
                .0
                .len()
            });
        });
    }
    group.finish();
}

fn known_values(c: &mut Criterion) {
    let mut group = c.benchmark_group("known-values");
    for entries in [10, 1_000, 10_000] {
        let initial: String = (0..entries)
            .map(|i| format!("password=Fixture{i:08x}xyz\n"))
            .collect();
        let (mut vault, state) = vault_for(&initial);
        let input = format!("Use (Fixture{:08x}xyz).", entries - 1);
        group.bench_function(BenchmarkId::new("loaded", entries), |b| {
            b.iter(|| {
                let mut loaded = Vault::from_bytes(black_box(&state)).unwrap();
                black_box(tokenize(&input, Selection::ALL, &mut loaded).unwrap().len());
            });
        });
        group.bench_function(BenchmarkId::new("warm", entries), |b| {
            b.iter(|| black_box(tokenize(black_box(&input), Selection::ALL, &mut vault).unwrap()));
        });
    }
    group.finish();
}

criterion_group! {
    name = benches;
    config = Criterion::default();
    targets = masking, restoration, deltas, state, known_values
}
criterion_main!(benches);
