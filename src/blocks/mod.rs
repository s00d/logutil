//! Из чего сложен экран. Вкладки описаны в `config/screens.toml` и `.logutil.toml`; здесь это описание, ответы на
//! вопросы блоков (`answers`), страница с выбранным на ней (`page`) и ячейки таблиц (`table`). Рисует их `ui`,
//! печатает `console`: одни и те же данные в двух видах.

pub mod answers;
pub mod facts;
pub mod list;
pub mod page;
pub mod series;
pub mod table;

use anyhow::{Result, ensure};
use indexmap::IndexMap;
use list::Sort;
use serde::Deserialize;
use table::Field;

#[derive(Deserialize, Clone)]
pub struct Tab {
    pub name: String,
    /// Для экрана в 80 столбцов.
    #[serde(default)]
    pub short: String,
    pub layout: Layout,
    #[serde(flatten)]
    pub blocks: IndexMap<String, Block>,
}

/// Блок или несколько: друг под другом, внутри рядом, и так далее.
#[derive(Deserialize, Clone)]
#[serde(untagged)]
pub enum Layout {
    Block(String),
    Group(Vec<Layout>),
}

impl Layout {
    pub fn names(&self) -> Vec<&str> {
        match self {
            Layout::Block(name) => vec![name],
            Layout::Group(parts) => parts.iter().flat_map(Layout::names).collect(),
        }
    }
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Show {
    Table,
    Records,
    Chart,
    Heatmap,
    Numbers,
    Summary,
}

#[derive(Deserialize, Clone, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Block {
    table: Option<Words>,
    show: Option<Show>,
    pub title: String,
    pub empty: String,
    pub r#where: String,
    of: Option<Words>,
    pub sort: Sort,
    pub columns: Vec<Field>,
    pub width: String,
    pub height: String,
    pub wide: u16,
    pub tall: u16,
    pub regroup: bool,
}

/// Одно слово или несколько.
#[derive(Deserialize, Clone)]
#[serde(untagged)]
enum Words {
    One(String),
    Many(Vec<String>),
}

fn words(words: &Option<Words>) -> &[String] {
    match words {
        None => &[],
        Some(Words::One(word)) => std::slice::from_ref(word),
        Some(Words::Many(words)) => words,
    }
}

impl Block {
    pub fn by(field: &str) -> Block {
        Block {
            table: Some(Words::One(field.into())),
            ..Block::default()
        }
    }

    pub fn show(&self) -> Show {
        self.show.unwrap_or(Show::Table)
    }

    /// Поля таблицы: берётся первое, которое есть.
    pub fn fields(&self) -> &[String] {
        words(&self.table)
    }

    /// Блоки, за выбором в которых следит этот.
    pub fn of(&self) -> &[String] {
        words(&self.of)
    }

    /// По блоку можно ходить.
    pub fn is_active(&self) -> bool {
        matches!(self.show(), Show::Table | Show::Records | Show::Heatmap)
    }
}

impl Tab {
    /// Вкладка из одного блока.
    pub fn single(block: Block) -> Tab {
        Tab {
            name: String::new(),
            short: String::new(),
            layout: Layout::Block("only".into()),
            blocks: [("only".to_string(), block)].into_iter().collect(),
        }
    }

    pub fn check(&self) -> Result<()> {
        ensure!(!self.name.is_empty(), "the tab has no name");
        let names = self.layout.names();
        ensure!(!names.is_empty(), "the tab «{}» shows no blocks", self.name);
        for name in &names {
            ensure!(
                self.blocks.contains_key(*name),
                "layout of the tab «{}» names «{name}», but there is no [tab.{name}]",
                self.name
            );
        }
        for (name, block) in &self.blocks {
            ensure!(
                names.contains(&name.as_str()),
                "[tab.{name}] of the tab «{}» is not in its layout",
                self.name
            );
            ensure!(
                block.table.is_some() != block.show.is_some(),
                "[tab.{name}] needs either table = \"FIELD\" or show = \"records\", \"chart\", \"heatmap\", \"numbers\", \"summary\""
            );
            for of in block.of() {
                ensure!(
                    of != name && self.blocks.get(of).is_some_and(Block::is_active),
                    "[tab.{name}] follows «{of}», but there is no such table"
                );
            }
            for size in [&block.width, &block.height] {
                ensure!(
                    size.is_empty()
                        || size == "fit"
                        || size.trim_end_matches('%').parse::<u16>().is_ok(),
                    "[tab.{name}]: «{size}» is not a size, write \"40\" or \"40%\""
                );
            }
        }
        Ok(())
    }

    /// Вкладку зовут так, как она подписана в журнале любого вида.
    pub fn is_named(&self, name: &str) -> bool {
        [false, true]
            .iter()
            .any(|messages| self.title(*messages).eq_ignore_ascii_case(name))
    }

    pub fn title(&self, messages: bool) -> String {
        fill(&self.name, messages, &[])
    }
}

/// Подставляет в название то, что есть в журнале: `Top {who}` -> `Top clients` или `Top sources`.
pub fn fill(text: &str, messages: bool, more: &[(&str, &str)]) -> String {
    let own = if messages {
        ["sources", "messages", "records", "levels"]
    } else {
        ["clients", "URLs", "requests", "statuses"]
    };
    let mut text = text.to_string();
    for (name, value) in ["who", "what", "records", "class"]
        .into_iter()
        .zip(own)
        .chain(more.iter().copied())
    {
        if text.contains('{') {
            text = text.replace(&format!("{{{name}}}"), value);
        }
    }
    let mut letters = text.chars();
    letters
        .next()
        .map(|first| first.to_uppercase().chain(letters).collect())
        .unwrap_or_default()
}
