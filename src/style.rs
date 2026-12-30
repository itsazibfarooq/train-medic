//! How Train Medic looks in a terminal, so that its messages stand out from the
//! job's own output. Files and pipes get plain text.

use crate::analyze::Stream;
use std::io::{self, IsTerminal, Write};

const LOGO: &str = "✚ train-medic";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Info,
    Good,
    Warning,
    Bad,
}

impl Tone {
    fn icon(self) -> &'static str {
        match self {
            Tone::Info => "•",
            Tone::Good => "✔",
            Tone::Warning => "▲",
            Tone::Bad => "✖",
        }
    }

    fn color(self) -> &'static str {
        match self {
            Tone::Info => "36",
            Tone::Good => "32",
            Tone::Warning => "33",
            Tone::Bad => "31",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorChoice {
    Auto,
    Always,
    Never,
}

impl std::str::FromStr for ColorChoice {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<ColorChoice, Self::Err> {
        match text {
            "auto" => Ok(ColorChoice::Auto),
            "always" => Ok(ColorChoice::Always),
            "never" => Ok(ColorChoice::Never),
            _ => Err("expected auto, always or never"),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Style {
    /// Draw the badge, icons and lines. False means plain text.
    pub fancy: bool,
    pub color: bool,
}

impl Style {
    pub fn new(choice: ColorChoice, terminal: bool) -> Style {
        let dumb = std::env::var_os("TERM").is_some_and(|t| t == "dumb");
        // See https://no-color.org
        let no_color = std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty());
        match choice {
            ColorChoice::Always => Style { fancy: true, color: true },
            ColorChoice::Never => Style { fancy: terminal && !dumb, color: false },
            ColorChoice::Auto => Style { fancy: terminal && !dumb, color: terminal && !dumb && !no_color },
        }
    }

    pub fn paint(self, codes: &str, text: &str) -> String {
        if self.color {
            format!("\x1b[{codes}m{text}\x1b[0m")
        } else {
            text.to_string()
        }
    }

    /// The name on a coloured background: the mark that says who is speaking.
    pub fn badge(self) -> String {
        if self.color {
            self.paint("1;30;46", &format!(" {LOGO} "))
        } else {
            format!("[{LOGO}]")
        }
    }

    pub fn tone(self, tone: Tone, text: &str) -> String {
        self.paint(&format!("1;{}", tone.color()), &format!("{} {text}", tone.icon()))
    }
}

/// The terminal, shared by the job's output and Train Medic's messages.
pub struct Screen {
    pub style: Style,
    stdout_visible: bool,
    /// The job has written part of a line, such as a progress bar.
    mid_line: bool,
}

impl Screen {
    pub fn new(style: Style) -> Screen {
        Screen { style, stdout_visible: io::stdout().is_terminal(), mid_line: false }
    }

    /// Copies the job's output unchanged.
    pub fn job(&mut self, stream: Stream, bytes: &[u8]) {
        // A closed terminal must not end the watch.
        let _ = match stream {
            Stream::Stdout => io::stdout().write_all(bytes).and_then(|_| io::stdout().flush()),
            _ => io::stderr().write_all(bytes),
        };
        if stream != Stream::Stdout || self.stdout_visible {
            self.mid_line = bytes.last().is_some_and(|b| *b != b'\n');
        }
    }

    pub fn note(&mut self, tone: Tone, message: &str) {
        if self.style.fancy {
            let message = self.style.tone(tone, message);
            self.write(&format!("{} {message}\n", self.style.badge()));
        } else {
            self.write(&format!("[train-medic] {message}\n"));
        }
    }

    /// Writes Train Medic's own text, on a fresh line when styled.
    pub fn write(&mut self, text: &str) {
        let start = match (self.style.fancy, self.mid_line, self.style.color) {
            (true, true, true) => "\x1b[0m\n",
            (true, true, false) => "\n",
            (true, false, true) => "\x1b[0m",
            _ => "",
        };
        let _ = io::stderr().write_all(format!("{start}{text}").as_bytes());
        self.mid_line = false;
    }
}

/// Columns in the terminal behind a file descriptor.
pub fn width(fd: libc::c_int) -> usize {
    // SAFETY: ioctl fills in the struct, and an error leaves it zeroed.
    let size = unsafe {
        let mut size: libc::winsize = std::mem::zeroed();
        libc::ioctl(fd, libc::TIOCGWINSZ, &mut size);
        size
    };
    if size.ws_col == 0 { 80 } else { size.ws_col as usize }
}
