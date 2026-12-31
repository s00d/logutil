//! The order of data: `config` gathers the settings, `data` reads and counts, parsing lines through `format` and
//! checking them through `checks`, `ui` and `console` show. `cli` is the options, `mode` is what to do with them.

pub mod blocks;
pub mod checks;
pub mod cli;
pub mod config;
pub mod console;
pub mod data;
pub mod format;
pub mod mode;
pub mod search;
pub mod text;
pub mod ui;
