//! Порядок данных: `config` собирает настройки, `data` читает и считает, разбирая строки через `format` и проверяя
//! их через `checks`, `ui` и `console` показывают. `cli` это параметры, `mode` это что с ними делать.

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
