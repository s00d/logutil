//! What the screen is made of. Tabs are described in `config/screens.toml` and `.logutil.toml`; here are that
//! description, the answers to the questions of blocks (`answers`), a page with what is selected on it (`page`) and
//! the cells of tables (`table`). `ui` draws them, `console` prints them: the same data in two views.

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
    /// For a screen of 80 columns.
    #[serde(default)]
    pub short: String,
    /// Fields: the log must have at least one of them, otherwise there is no such tab.
    #[serde(default)]
    pub needs: Vec<String>,
    pub layout: Layout,
    #[serde(flatten)]
    pub blocks: IndexMap<String, Block>,
}

/// One block or several: one under another, inside side by side, and so on.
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

/// One word or several.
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

    /// Fields of the table: the first one that exists is taken.
    pub fn fields(&self) -> &[String] {
        words(&self.table)
    }

    /// Blocks whose selection this one follows.
    pub fn of(&self) -> &[String] {
        words(&self.of)
    }

    /// The keys can move in this block.
    pub fn is_active(&self) -> bool {
        matches!(self.show(), Show::Table | Show::Records | Show::Heatmap)
    }
}

impl Tab {
    /// A tab of one block.
    pub fn single(block: Block) -> Tab {
        Tab {
            name: String::new(),
            short: String::new(),
            needs: Vec::new(),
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

    /// A tab is called as it is labelled in a log of any kind.
    pub fn is_named(&self, name: &str) -> bool {
        [false, true]
            .iter()
            .any(|messages| self.title(*messages).eq_ignore_ascii_case(name))
    }

    pub fn title(&self, messages: bool) -> String {
        fill(&self.name, messages, &[])
    }
}

/// Puts into a title what the log has: `Top {who}` -> `Top clients` or `Top sources`.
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
