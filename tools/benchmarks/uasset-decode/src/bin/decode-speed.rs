//! Times the parser on packages held in memory, for comparison with `blood/speed`, which has the
//! same options, operations and output. `run-speed.py` runs both.
//!
//! The operations that visit fold everything they decoded into one number. Both parsers must reach
//! the same one, so neither can win by leaving work out or putting it off.
#![deny(unsafe_code)]

use std::error::Error;
use std::fs;
use std::hint::black_box;
use std::time::{Duration, Instant};

use serde_json::json;
use uasset_inspection::projection::TextDecodeFilter;
use uasset_parser::Package;
use uasset_parser::schema::embedded_source_model;

#[path = "decode-speed/canon.rs"]
mod canon;
#[cfg(feature = "count-allocations")]
#[path = "../counting_allocator.rs"]
mod counting_allocator;
// The walk is the dump's, without the parts that only the dump needs.
#[allow(dead_code)]
#[path = "canonical-dump/model.rs"]
mod model;
#[path = "decode-speed/visit.rs"]
mod visit;

use canon::Canon;
use visit::{decode, visit, visit_header, visit_index};

#[cfg(all(feature = "count-allocations", feature = "mimalloc"))]
compile_error!("allocations are counted on the system allocator");
#[cfg(feature = "count-allocations")]
#[global_allocator]
static HEAP: counting_allocator::CountingAllocator = counting_allocator::CountingAllocator;
#[cfg(feature = "mimalloc")]
#[global_allocator]
static HEAP: mimalloc::MiMalloc = mimalloc::MiMalloc;

type Fallible<T> = Result<T, Box<dyn Error>>;

/// Nested values are decoded and visited recursively.
const STACK_BYTES: usize = 256 * 1024 * 1024;
const USAGE: &str = "decode-speed --list <file> --operation <name> [--runs <count>] \
[--warmups <count>] [--batch-ms <milliseconds>]";

#[derive(Clone, Copy, PartialEq)]
enum Operation {
    /// Nothing, so a driver can subtract what the inputs themselves take.
    Load,
    /// Reads headers.
    Parse,
    /// Reads headers with their metadata, dependencies and gatherable texts, and visits them.
    Header,
    /// Reads headers as a search index does: dependencies and class paths, no other paths.
    Index,
    /// Decodes the exports of packages whose headers were read before.
    Decode,
    /// Reads headers and decodes exports.
    Combined,
    /// The same, and visits every value.
    Visit,
    /// The same with the text filter, which most properties do not pass.
    Text,
    /// Reads and decodes every package once and holds on to all of it.
    Keep,
}

const OPERATIONS: [(&str, Operation); 9] = [
    ("load", Operation::Load),
    ("parse", Operation::Parse),
    ("header", Operation::Header),
    ("index", Operation::Index),
    ("decode", Operation::Decode),
    ("combined", Operation::Combined),
    ("visit", Operation::Visit),
    ("text", Operation::Text),
    ("keep", Operation::Keep),
];

struct Input {
    bytes: Vec<u8>,
    /// Only for [`Operation::Decode`].
    package: Option<Package>,
}

/// Runs the operation once over every input. Returns the folded number, or the number of exports
/// for operations that do not visit.
#[inline(never)]
fn pass(inputs: &[Input], operation: Operation) -> u64 {
    let mut canon = Canon::default();
    let mut exports = 0;
    for input in inputs {
        let source = black_box(input.bytes.as_slice());
        if operation == Operation::Index {
            if visit_index(&mut canon, source).is_none() {
                canon.null();
            }
            continue;
        }
        let parsed;
        let package = match &input.package {
            Some(package) => package,
            None => match Package::parse(source) {
                Ok(package) => {
                    parsed = package;
                    &parsed
                }
                Err(_) => {
                    canon.null();
                    continue;
                }
            },
        };
        exports += package.exports.len() as u64;
        match operation {
            Operation::Header => visit_header(&mut canon, source, package),
            Operation::Decode | Operation::Combined => {
                decode(source, package, None, |decoded| {
                    black_box(&decoded);
                });
            }
            Operation::Visit => {
                decode(source, package, None, |decoded| visit(&mut canon, &decoded))
            }
            Operation::Text => {
                decode(source, package, Some(&TextDecodeFilter), |decoded| {
                    visit(&mut canon, &decoded);
                });
            }
            _ => {
                black_box(package);
            }
        }
    }
    match operation {
        Operation::Header | Operation::Index | Operation::Visit | Operation::Text => canon.sum(),
        _ => exports,
    }
}

fn keep(inputs: &[Input]) -> u64 {
    let mut kept = Vec::with_capacity(inputs.len());
    for input in inputs {
        let Ok(package) = Package::parse(&input.bytes) else {
            continue;
        };
        let mut assets = Vec::with_capacity(package.exports.len());
        decode(&input.bytes, &package, None, |decoded| assets.push(decoded));
        kept.push((package, assets));
    }
    black_box(&kept)
        .iter()
        .map(|(_, assets)| assets.len() as u64)
        .sum()
}

struct Args {
    list: String,
    operation: Operation,
    name: String,
    runs: usize,
    warmups: usize,
    batch: Duration,
}

fn arguments() -> Fallible<Args> {
    let mut args = Args {
        list: String::new(),
        operation: Operation::Visit,
        name: "visit".to_owned(),
        runs: 11,
        warmups: 2,
        batch: Duration::from_millis(30),
    };
    let mut words = std::env::args().skip(1);
    while let Some(flag) = words.next() {
        let value = words
            .next()
            .ok_or_else(|| format!("{flag} requires a value\n{USAGE}"))?;
        match flag.as_str() {
            "--list" => args.list = value,
            "--operation" => {
                args.operation = OPERATIONS
                    .iter()
                    .find(|(name, _)| *name == value)
                    .ok_or_else(|| format!("unknown operation: {value}\n{USAGE}"))?
                    .1;
                args.name = value;
            }
            "--runs" => args.runs = value.parse()?,
            "--warmups" => args.warmups = value.parse()?,
            "--batch-ms" => args.batch = Duration::from_millis(value.parse()?),
            _ => return Err(format!("unknown argument: {flag}\n{USAGE}").into()),
        }
    }
    if args.list.is_empty() || args.runs == 0 {
        return Err(USAGE.into());
    }
    Ok(args)
}

fn run() -> Fallible<()> {
    let args = arguments()?;
    let mut inputs = Vec::new();
    for path in fs::read_to_string(&args.list)?.lines() {
        let bytes = fs::read(path).map_err(|error| format!("{path}: {error}"))?;
        let package = (args.operation == Operation::Decode)
            .then(|| Package::parse(&bytes).ok())
            .flatten();
        inputs.push(Input { bytes, package });
    }
    black_box(embedded_source_model());
    let bytes: usize = inputs.iter().map(|input| input.bytes.len()).sum();
    let mut result = 0;
    let mut samples = Vec::new();
    let mut iterations = 1;
    match args.operation {
        Operation::Load => {}
        Operation::Keep => {
            let started = Instant::now();
            result = keep(&inputs);
            samples.push(started.elapsed().as_nanos() as u64);
        }
        operation => {
            for _ in 0..args.warmups {
                black_box(pass(&inputs, operation));
            }
            let started = Instant::now();
            result = pass(&inputs, operation);
            let batch = args.batch.as_secs_f64() / started.elapsed().as_secs_f64();
            iterations = batch.ceil().clamp(1.0, 100_000.0) as u64;
            for _ in 0..args.runs {
                let started = Instant::now();
                for _ in 0..iterations {
                    if black_box(pass(&inputs, operation)) != result {
                        return Err("two passes over the same packages differ".into());
                    }
                }
                samples.push(started.elapsed().as_nanos() as u64 / iterations);
            }
        }
    }
    #[cfg(feature = "count-allocations")]
    let heap = {
        let started = counting_allocator::start();
        black_box(match args.operation {
            Operation::Keep => keep(&inputs),
            operation => pass(&inputs, operation),
        });
        let used = counting_allocator::finish(started);
        json!({"allocations": used.count, "bytes": used.bytes, "peakBytes": used.peak})
    };
    #[cfg(not(feature = "count-allocations"))]
    let heap = serde_json::Value::Null;
    println!(
        "{}",
        json!({
            "parser": "rust",
            "operation": args.name,
            "packages": inputs.len(),
            "bytes": bytes,
            "result": format!("{result:016x}"),
            "iterations": iterations,
            "samplesNs": samples,
            "heap": heap,
        })
    );
    Ok(())
}

fn main() -> Fallible<()> {
    std::thread::Builder::new()
        .stack_size(STACK_BYTES)
        .spawn(|| {
            if let Err(error) = run() {
                eprintln!("decode-speed: {error}");
                std::process::exit(1);
            }
        })?
        .join()
        .map_err(|_| "decode-speed failed".into())
}
