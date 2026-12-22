//! Line-delimited JSON output for scans that report many results.

use std::io::{self, Write};
use std::sync::mpsc::sync_channel;

use rayon::prelude::*;
use serde::Serialize;

/// Rendered text one batch aims for: enough that every core has work, small beside the results.
const BATCH_BYTES: usize = 16 * 1024 * 1024;

/// Renders `items` with `line` on every core and writes them to `output` in order. Items are
/// dropped as they are rendered. Batches are sized by the text the last one gave, however long a
/// line is, and at most three of them are held: one rendering, one waiting and one being written.
///
/// # Errors
///
/// Returns the first rendering or writing error; nothing after it is written.
pub(crate) fn write_lines<T: Send>(
    output: &mut (impl Write + Send),
    items: Vec<T>,
    line: impl Fn(T, &mut Vec<u8>) -> serde_json::Result<()> + Sync,
) -> io::Result<()> {
    let tasks = rayon::current_num_threads() * 2;
    let render = |items: Vec<T>| {
        let block_items = items.len().div_ceil(tasks);
        items
            .into_par_iter()
            .chunks(block_items)
            .map(|items| {
                let mut block = Vec::new();
                for item in items {
                    line(item, &mut block)?;
                }
                Ok(block)
            })
            .collect::<io::Result<Vec<_>>>()
    };
    std::thread::scope(|scope| {
        let (rendered, receive) = sync_channel::<Vec<Vec<u8>>>(1);
        let writer = scope.spawn(move || {
            for block in receive.into_iter().flatten() {
                output.write_all(&block)?;
            }
            output.flush()
        });
        let mut items = items.into_iter();
        let mut batch_items = tasks;
        let rendering = loop {
            let batch = items.by_ref().take(batch_items).collect::<Vec<_>>();
            if batch.is_empty() {
                break Ok(());
            }
            let blocks = match render(batch) {
                Ok(blocks) => blocks,
                Err(error) => break Err(error),
            };
            let bytes = blocks.iter().map(Vec::len).sum::<usize>();
            batch_items = next_batch_items(batch_items, bytes);
            // The writer stops receiving only when it failed, which it reports below.
            if rendered.send(blocks).is_err() {
                break Ok(());
            }
        };
        drop(rendered);
        let written = writer
            .join()
            .unwrap_or_else(|_| Err(io::Error::other("the output writer stopped")));
        rendering.and(written)
    })
}

/// How many items the next batch takes, after `items` gave `bytes`. It grows stepwise, so short
/// lines before long ones do not size a batch the long ones overfill.
fn next_batch_items(items: usize, bytes: usize) -> usize {
    (items.saturating_mul(BATCH_BYTES) / bytes.max(1)).clamp(1, items.saturating_mul(4))
}

/// Appends `value` and a newline.
pub(crate) fn json_line<T: Serialize>(out: &mut Vec<u8>, value: &T) -> serde_json::Result<()> {
    serde_json::to_writer(&mut *out, value)?;
    out.push(b'\n');
    Ok(())
}

/// Appends `value`, which must serialize to an object, with `"event":"<event>"` as its first
/// member, and a newline.
pub(crate) fn tagged_json_line<T: Serialize>(
    out: &mut Vec<u8>,
    event: &str,
    value: &T,
) -> serde_json::Result<()> {
    out.extend_from_slice(b"{\"event\":");
    serde_json::to_writer(&mut *out, event)?;
    let object = out.len();
    json_line(out, value)?;
    debug_assert_eq!(out.get(object), Some(&b'{'));
    // The object's own opening brace becomes the separator before its first member.
    if out[object..] == *b"{}\n" {
        out.remove(object);
    } else {
        out[object] = b',';
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_keep_their_order_in_small_and_large_outputs() {
        for count in [0, 1, 257, 100_003] {
            let mut written = Vec::new();
            write_lines(&mut written, (0..count).collect(), |item: usize, out| {
                json_line(out, &item)
            })
            .unwrap();
            let expected = (0..count).map(|item| format!("{item}\n"));
            assert_eq!(
                String::from_utf8(written).unwrap(),
                expected.collect::<String>()
            );
        }
    }

    #[test]
    fn a_batch_is_sized_by_its_text_whatever_the_length_of_its_lines() {
        for line in [1, 600, 7_000, 300_000, BATCH_BYTES * 2] {
            let mut items = 64;
            for _ in 0..20 {
                items = next_batch_items(items, items * line);
            }
            assert_eq!(items, (BATCH_BYTES / line).max(1), "{line} bytes a line");
        }
        assert_eq!(next_batch_items(64, 64), 256);
    }

    #[test]
    fn a_failing_output_ends_the_write_with_its_error() {
        struct Closed(usize);
        impl Write for Closed {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.0 += 1;
                if self.0 > 2 {
                    return Err(io::ErrorKind::BrokenPipe.into());
                }
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        for count in [1_000, 100_000] {
            let error = write_lines(&mut Closed(0), vec![1_u8; count], |item, out| {
                json_line(out, &item)
            })
            .unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
        }
    }

    #[test]
    fn a_tagged_line_puts_the_event_before_the_members_of_its_object() {
        #[derive(Serialize)]
        struct Entry<'a> {
            path: &'a str,
        }
        #[derive(Serialize)]
        struct Empty {}
        let mut out = Vec::new();
        tagged_json_line(&mut out, "asset", &Entry { path: "a{}\n" }).unwrap();
        tagged_json_line(&mut out, "summary", &Empty {}).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "{\"event\":\"asset\",\"path\":\"a{}\\n\"}\n{\"event\":\"summary\"}\n"
        );
    }
}
