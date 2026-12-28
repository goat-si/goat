//! The person at the terminal: what a command tells them on stderr, and the lines they type.
//!
//! Lines are read on a thread of their own, so a command can wait for a line and for the host at once. A secret is read
//! with the terminal's echo off. The echo comes back when the console is dropped, whatever ended the command.

#[cfg(test)]
use std::collections::VecDeque;
use std::io::{BufRead as _, Write as _};
#[cfg(test)]
use std::sync::{Arc, Mutex};

use tokio::sync::mpsc;

use crate::cli::CliOutcome;
use crate::cli::domains::auth_cmd::detect_thread_env_var;

pub(super) struct Console {
    /// Somebody can answer: a terminal on both sides that is not a GOAT thread's shell, whose output is stored.
    can_type: bool,
    in_thread: bool,
    reader: Option<Reader>,
    echo: Echo,
    #[cfg(test)]
    said: Option<Arc<Mutex<Vec<String>>>>,
    #[cfg(test)]
    scripted_lines: Option<VecDeque<String>>,
    #[cfg(test)]
    asked_scripted: bool,
}

struct Reader {
    ask: std::sync::mpsc::Sender<()>,
    lines: mpsc::UnboundedReceiver<Option<String>>,
    /// A line was asked for and did not come yet.
    waiting: bool,
}

impl Reader {
    fn start() -> Self {
        let (ask, asked) = std::sync::mpsc::channel::<()>();
        let (typed, lines) = mpsc::unbounded_channel();
        // Not joined: a read of the terminal cannot be interrupted, and the process exits past it.
        std::thread::spawn(move || {
            while asked.recv().is_ok() {
                let mut line = String::new();
                let read = std::io::stdin().lock().read_line(&mut line);
                let line = matches!(read, Ok(n) if n > 0)
                    .then(|| line.trim_end_matches(['\r', '\n']).to_owned());
                if typed.send(line).is_err() {
                    return;
                }
            }
        });
        Self {
            ask,
            lines,
            waiting: false,
        }
    }
}

impl Console {
    pub(super) fn open(json: bool) -> Self {
        use std::io::IsTerminal as _;
        let env = |name: &str| std::env::var_os(name);
        Self {
            can_type: crate::connect::person_at_terminal(
                json,
                std::io::stdin().is_terminal(),
                std::io::stderr().is_terminal(),
                env,
            ),
            in_thread: detect_thread_env_var(env).is_some(),
            reader: None,
            echo: Echo::default(),
            #[cfg(test)]
            said: None,
            #[cfg(test)]
            scripted_lines: None,
            #[cfg(test)]
            asked_scripted: false,
        }
    }

    #[cfg(test)]
    pub(crate) fn for_test(
        can_type: bool,
        in_thread: bool,
        said: Option<Arc<Mutex<Vec<String>>>>,
        lines: Option<Vec<String>>,
    ) -> Self {
        Self {
            can_type,
            in_thread,
            reader: None,
            echo: Echo::default(),
            said,
            scripted_lines: lines.map(VecDeque::from),
            asked_scripted: false,
        }
    }

    pub(super) fn can_type(&self) -> bool {
        self.can_type
    }

    /// What this command prints is kept in a GOAT thread.
    pub(super) fn in_thread(&self) -> bool {
        self.in_thread
    }

    pub(super) fn say(&self, text: &str) {
        #[cfg(test)]
        if let Some(said) = &self.said {
            said.lock().expect("test console log").push(text.to_owned());
            return;
        }
        eprintln!("{text}");
    }

    /// Asks for one line, which [Self::line] returns. hidden turns the echo off before the prompt shows.
    pub(super) fn ask(&mut self, prompt: &str, hidden: bool) -> Result<(), CliOutcome> {
        #[cfg(test)]
        if self.scripted_lines.is_some() {
            if let Some(said) = &self.said
                && !prompt.is_empty()
            {
                said.lock()
                    .expect("test console log")
                    .push(prompt.to_owned());
            }
            self.asked_scripted = true;
            return Ok(());
        }
        let echo = if hidden {
            self.echo.off()
        } else {
            self.echo.restore();
            Ok(())
        };
        echo.map_err(|why| {
            CliOutcome::error(
                "interactive_terminal_required",
                format!("this terminal cannot hide what you type ({why})"),
            )
        })?;
        eprint!("{prompt}");
        let _ = std::io::stderr().flush();
        let reader = self.reader.get_or_insert_with(Reader::start);
        if !reader.waiting {
            reader.waiting = reader.ask.send(()).is_ok();
        }
        Ok(())
    }

    /// The line asked for. Never ends while none was asked for.
    pub(super) async fn line(&mut self) -> Result<String, CliOutcome> {
        #[cfg(test)]
        if let Some(lines) = self.scripted_lines.as_mut() {
            if !self.asked_scripted {
                return std::future::pending().await;
            }
            self.asked_scripted = false;
            return lines.pop_front().ok_or_else(|| {
                CliOutcome::error(
                    "interactive_terminal_required",
                    "the terminal closed before an answer was typed",
                )
            });
        }
        let Some(reader) = self.reader.as_mut().filter(|r| r.waiting) else {
            return std::future::pending().await;
        };
        let line = reader.lines.recv().await.flatten();
        reader.waiting = false;
        if self.echo.is_off() {
            // The person's own Enter was not shown.
            eprintln!();
        }
        line.ok_or_else(|| {
            CliOutcome::error(
                "interactive_terminal_required",
                "the terminal closed before an answer was typed",
            )
        })
    }

    /// A yes or no question. Anything but yes is no.
    pub(super) async fn confirm(&mut self, question: &str) -> Result<bool, CliOutcome> {
        self.ask(&format!("{question} [y/N] "), false)?;
        let answer = self.line().await?;
        Ok(matches!(
            answer.trim().to_ascii_lowercase().as_str(),
            "y" | "yes"
        ))
    }
}

/// The echo of the terminal on standard input, put back as it was on drop.
#[derive(Default)]
struct Echo {
    #[cfg(unix)]
    before: Option<libc::termios>,
    #[cfg(windows)]
    before: Option<u32>,
    #[cfg(not(any(unix, windows)))]
    before: Option<()>,
}

impl Echo {
    fn is_off(&self) -> bool {
        self.before.is_some()
    }
}

impl Drop for Echo {
    fn drop(&mut self) {
        self.restore();
    }
}

#[cfg(unix)]
impl Echo {
    fn off(&mut self) -> std::io::Result<()> {
        if self.is_off() {
            return Ok(());
        }
        // SAFETY: termios is plain data, filled by tcgetattr before it is read.
        let mut mode: libc::termios = unsafe { std::mem::zeroed() };
        // SAFETY: an out-pointer to a local and the process's own standard input.
        if unsafe { libc::tcgetattr(libc::STDIN_FILENO, &mut mode) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        let before = mode;
        mode.c_lflag &= !(libc::ECHO | libc::ECHONL);
        // SAFETY: a valid termios and the process's own standard input.
        if unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &mode) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        self.before = Some(before);
        Ok(())
    }

    fn restore(&mut self) {
        if let Some(before) = self.before.take() {
            // SAFETY: the termios tcgetattr returned for the same standard input.
            unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &before) };
        }
    }
}

#[cfg(windows)]
impl Echo {
    fn off(&mut self) -> std::io::Result<()> {
        use windows_sys::Win32::System::Console::{
            ENABLE_ECHO_INPUT, GetConsoleMode, GetStdHandle, STD_INPUT_HANDLE, SetConsoleMode,
        };
        if self.is_off() {
            return Ok(());
        }
        let mut mode = 0u32;
        // SAFETY: console mode calls on the process's own standard input handle, with an out-pointer to a local.
        let changed = unsafe {
            let input = GetStdHandle(STD_INPUT_HANDLE);
            GetConsoleMode(input, &mut mode) != 0
                && SetConsoleMode(input, mode & !ENABLE_ECHO_INPUT) != 0
        };
        if !changed {
            return Err(std::io::Error::last_os_error());
        }
        self.before = Some(mode);
        Ok(())
    }

    fn restore(&mut self) {
        use windows_sys::Win32::System::Console::{GetStdHandle, STD_INPUT_HANDLE, SetConsoleMode};
        if let Some(before) = self.before.take() {
            // SAFETY: the mode GetConsoleMode returned for the same standard input handle.
            unsafe { SetConsoleMode(GetStdHandle(STD_INPUT_HANDLE), before) };
        }
    }
}

#[cfg(not(any(unix, windows)))]
impl Echo {
    fn off(&mut self) -> std::io::Result<()> {
        Err(std::io::ErrorKind::Unsupported.into())
    }

    fn restore(&mut self) {}
}
