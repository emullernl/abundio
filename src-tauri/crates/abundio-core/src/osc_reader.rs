//! Reads one kind of OSC report (`ESC ] <prefix> <payload> BEL` or `ESC \`)
//! from a PTY's raw output, for the sequences `alacritty_terminal` does not
//! report: a **Program status** (`program_status.rs`) and a **Progress
//! status** (`progress_status.rs`).

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;

enum At {
    Ground,
    /// After an ESC, with this many bytes of the prefix matched.
    Prefix(usize),
    Payload,
    /// An ESC inside the payload: `\` ends the report, anything else breaks
    /// it off.
    PayloadEsc,
}

/// One PTY's reader: it keeps its place between reads, so a report may be
/// split anywhere.
pub struct OscReader {
    /// What follows the ESC, from the `]` on.
    prefix: &'static [u8],
    /// How much of a payload is kept; the rest is read past and dropped.
    max_payload: usize,
    at: At,
    payload: Vec<u8>,
}

impl OscReader {
    pub fn new(prefix: &'static [u8], max_payload: usize) -> Self {
        Self { prefix, max_payload, at: At::Ground, payload: Vec::new() }
    }

    /// What `read` makes of each whole report in `data`, in order.
    pub fn parse<T>(&mut self, data: &[u8], read: impl Fn(&[u8]) -> Option<T>) -> Vec<T> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < data.len() {
            if matches!(self.at, At::Ground) {
                // The common case: skip straight to the next escape.
                let Some(next) = data[i..].iter().position(|&b| b == ESC) else { break };
                i += next + 1;
                self.at = At::Prefix(0);
                continue;
            }
            if self.step(data[i]) {
                out.extend(read(&self.payload));
            }
            i += 1;
        }
        out
    }

    /// Whether `b` ended a report, now whole in `payload`.
    fn step(&mut self, b: u8) -> bool {
        let mut ended = false;
        self.at = match self.at {
            At::Prefix(n) if b == self.prefix[n] => {
                if n + 1 == self.prefix.len() {
                    self.payload.clear();
                    At::Payload
                } else {
                    At::Prefix(n + 1)
                }
            }
            At::PayloadEsc if b == b'\\' => {
                ended = true;
                At::Ground
            }
            // Any other sequence; an ESC starts the next one.
            At::Ground | At::Prefix(_) | At::PayloadEsc => {
                if b == ESC {
                    At::Prefix(0)
                } else if matches!(self.at, At::PayloadEsc) && b == self.prefix[0] {
                    At::Prefix(1)
                } else {
                    At::Ground
                }
            }
            At::Payload => match b {
                BEL => {
                    ended = true;
                    At::Ground
                }
                ESC => At::PayloadEsc,
                _ => {
                    if self.payload.len() < self.max_payload {
                        self.payload.push(b);
                    }
                    At::Payload
                }
            },
        };
        ended
    }
}
