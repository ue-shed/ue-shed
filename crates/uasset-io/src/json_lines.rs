//! Line-delimited JSON output for scans that report many results.

use std::io::{self, Write};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

use serde::Serialize;

/// Items in each of the first blocks, before any line has shown its length.
const FIRST_BLOCK_ITEMS: usize = 8;
/// Text a block aims for.
const BLOCK_BYTES: usize = 256 * 1024;
/// A renderer hands its text over once it holds this much, or one longer line.
const PIECE_BYTES: usize = 1024 * 1024;
/// Text that may wait for the output before renderers stop working ahead of it. One line can be
/// hundreds of megabytes (a full-depth scan of large meshes), so a smaller limit leaves most
/// renderers waiting behind a few of those. Rendered items are freed, which offsets most of it.
const AHEAD_BYTES: usize = 1024 * 1024 * 1024;

/// Renders `items` with `line` on every core and writes them to `output` in order. Items are
/// dropped as they are rendered. However long the lines are, the text that waits for `output` stays
/// within [`AHEAD_BYTES`] and one more piece a renderer.
///
/// # Errors
///
/// Returns the first rendering or writing error; nothing after it is written.
pub(crate) fn write_lines<T: Send>(
    output: &mut impl Write,
    items: Vec<T>,
    line: impl Fn(T, &mut Vec<u8>) -> serde_json::Result<()> + Sync,
) -> io::Result<()> {
    let limits = Limits {
        renderers: std::thread::available_parallelism().map_or(4, std::num::NonZeroUsize::get),
        piece_bytes: PIECE_BYTES,
        ahead_bytes: AHEAD_BYTES,
    };
    write_lines_within(limits, output, items, line)
}

struct Limits {
    renderers: usize,
    piece_bytes: usize,
    ahead_bytes: usize,
}

type Piece = serde_json::Result<Vec<u8>>;

/// What the renderers and the writer share. Blocks are numbered in the order they are taken, which
/// is the order they are written.
struct State<I> {
    items: I,
    block_items: usize,
    taken: usize,
    /// Where each taken block's text will be read; `None` once every item is taken.
    blocks: Option<Sender<Receiver<Piece>>>,
    /// The block being written, and how much of it has been.
    writing: usize,
    written: usize,
    /// Text handed over and not yet written.
    waiting: usize,
    /// Writing ended, so nothing more is needed.
    stopped: bool,
}

struct Shared<I> {
    state: Mutex<State<I>>,
    changed: Condvar,
    limits: Limits,
}

impl<I> Shared<I> {
    fn state(&self) -> MutexGuard<'_, State<I>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Hands over text of `block`, `sent` bytes of it so far, and waits until there is room for
    /// more. The block being written has room once all of its text is written, so the output is
    /// never left waiting for a renderer that waits for it. `false` once writing ended.
    fn hand_over(&self, pieces: &Sender<Piece>, text: Vec<u8>, block: usize, sent: usize) -> bool {
        self.state().waiting += text.len();
        if pieces.send(Ok(text)).is_err() {
            return false;
        }
        let mut state = self.state();
        while !state.stopped
            && state.waiting >= self.limits.ahead_bytes
            && (state.writing, state.written) != (block, sent)
        {
            state = self
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        !state.stopped
    }
}

impl<I: Iterator> Shared<I> {
    /// The next block: its number, its items and where its text goes.
    fn take_block(&self) -> Option<(usize, Vec<I::Item>, Sender<Piece>)> {
        let mut state = self.state();
        let count = state.block_items;
        let items = state.items.by_ref().take(count).collect::<Vec<_>>();
        if items.is_empty() {
            state.blocks = None;
            return None;
        }
        let (pieces, read) = channel();
        state.blocks.as_ref()?.send(read).ok()?;
        let block = state.taken;
        state.taken += 1;
        Some((block, items, pieces))
    }

    /// Renders blocks until none are left or writing ended.
    fn render(&self, line: &impl Fn(I::Item, &mut Vec<u8>) -> serde_json::Result<()>) {
        while let Some((block, items, pieces)) = self.take_block() {
            let (count, mut sent) = (items.len(), 0);
            let mut text = Vec::new();
            for item in items {
                if let Err(error) = line(item, &mut text) {
                    let _ = pieces.send(Err(error));
                    return;
                }
                if text.len() >= self.limits.piece_bytes {
                    sent += text.len();
                    if !self.hand_over(&pieces, std::mem::take(&mut text), block, sent) {
                        return;
                    }
                }
            }
            sent += text.len();
            self.state().block_items = items_per_block(count, sent);
            if !self.hand_over(&pieces, text, block, sent) {
                return;
            }
        }
    }

    /// Writes every block's text in order.
    fn write(&self, output: &mut impl Write, blocks: Receiver<Receiver<Piece>>) -> io::Result<()> {
        for (block, pieces) in blocks.into_iter().enumerate() {
            {
                let mut state = self.state();
                (state.writing, state.written) = (block, 0);
            }
            self.changed.notify_all();
            for text in pieces {
                let text = text?;
                output.write_all(&text)?;
                let mut state = self.state();
                state.written += text.len();
                state.waiting -= text.len();
                drop(state);
                self.changed.notify_all();
            }
        }
        output.flush()
    }
}

/// Ends the renderers when writing ends, whether it finished, failed or panicked.
struct StopOnDrop<'a, I>(&'a Shared<I>);

impl<I> Drop for StopOnDrop<'_, I> {
    fn drop(&mut self) {
        self.0.state().stopped = true;
        self.0.changed.notify_all();
    }
}

fn write_lines_within<T: Send>(
    limits: Limits,
    output: &mut impl Write,
    items: Vec<T>,
    line: impl Fn(T, &mut Vec<u8>) -> serde_json::Result<()> + Sync,
) -> io::Result<()> {
    if items.is_empty() {
        return output.flush();
    }
    let renderers = limits
        .renderers
        .min(items.len().div_ceil(FIRST_BLOCK_ITEMS));
    let (blocks, rendered) = channel();
    let shared = Shared {
        state: Mutex::new(State {
            items: items.into_iter(),
            block_items: FIRST_BLOCK_ITEMS,
            taken: 0,
            blocks: Some(blocks),
            writing: 0,
            written: 0,
            waiting: 0,
            stopped: false,
        }),
        changed: Condvar::new(),
        limits,
    };
    std::thread::scope(|scope| {
        for _ in 0..renderers {
            scope.spawn(|| shared.render(&line));
        }
        let _stop = StopOnDrop(&shared);
        shared.write(output, rendered)
    })
}

/// How many items like the last `items`, which gave `bytes`, make a block of [`BLOCK_BYTES`].
fn items_per_block(items: usize, bytes: usize) -> usize {
    (items.saturating_mul(BLOCK_BYTES) / bytes.max(1)).clamp(1, 4_096)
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
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[test]
    fn lines_keep_their_order_in_small_and_large_outputs() {
        for count in [0, 1, FIRST_BLOCK_ITEMS + 1, 100_003] {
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

    /// Text waiting for a slow output stays within the limit, also when short lines turn into long
    /// ones and with a limit that every piece exceeds.
    #[test]
    fn text_waiting_for_the_output_is_bounded_when_lines_become_longer() {
        const RENDERERS: usize = 4;
        const PIECE: usize = 1_000;
        const LONG: usize = 5_000;
        struct Slow<'a> {
            waiting: &'a AtomicUsize,
            written: usize,
        }
        impl Write for Slow<'_> {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                std::thread::sleep(std::time::Duration::from_micros(200));
                self.waiting.fetch_sub(bytes.len(), Ordering::SeqCst);
                self.written += bytes.len();
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        for ahead_bytes in [1, 40_000] {
            let (waiting, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
            let lengths = [vec![10; 2_000], vec![LONG; 600]].concat();
            let expected = lengths.iter().sum::<usize>();
            let mut output = Slow {
                waiting: &waiting,
                written: 0,
            };
            let limits = Limits {
                renderers: RENDERERS,
                piece_bytes: PIECE,
                ahead_bytes,
            };
            write_lines_within(limits, &mut output, lengths, |length, out| {
                let now = waiting.fetch_add(length, Ordering::SeqCst) + length;
                most.fetch_max(now, Ordering::SeqCst);
                out.resize(out.len() + length, b'x');
                Ok(())
            })
            .unwrap();
            assert_eq!(output.written, expected);
            let bound = ahead_bytes + RENDERERS * (PIECE + LONG);
            let most = most.into_inner();
            assert!(most <= bound, "{most} bytes waited, over {bound}");
        }
    }

    #[test]
    fn a_block_holds_fewer_lines_the_longer_they_are() {
        assert_eq!(items_per_block(8, 8 * 512), BLOCK_BYTES / 512);
        assert_eq!(items_per_block(400, 400 * 64 * 1024), 4);
        assert_eq!(items_per_block(8, 8 * 1_500_000), 1);
        assert_eq!(items_per_block(8, 0), 4_096);
    }

    #[test]
    fn a_line_that_cannot_be_rendered_ends_the_output_before_it() {
        let mut written = Vec::new();
        let error = write_lines(&mut written, (0..1_000).collect(), |item: usize, out| {
            if item == 700 {
                return Err(serde::ser::Error::custom("no such line"));
            }
            json_line(out, &item)
        })
        .unwrap_err();
        assert!(error.to_string().contains("no such line"), "{error}");
        assert!(written.starts_with(b"0\n1\n2\n"));
        assert!(!String::from_utf8(written).unwrap().contains("701"));
    }

    #[test]
    fn a_failing_output_ends_the_write_with_its_error() {
        struct Closed(usize);
        impl Write for Closed {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                // The first block holds a few of the items, so there is always a second write.
                self.0 += 1;
                if self.0 > 1 {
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
