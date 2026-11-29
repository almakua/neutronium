mod color;
mod keys;
mod links;
mod mouse;
mod osc7;
mod pty;
mod render;
mod search;
mod shell;
mod terminal;

pub use terminal::{OpenPath, TaskFinished, TaskSpec, Terminal, init, task_key};
