//! One record of the log in memory: numbers and numbers of strings. The text is read from the file by offset.

use crate::format::meaning::{Level, METHODS, NO_DURATION, NO_SIZE, NO_TIME, POST};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Kind {
    /// An HTTP request (or a connection of a proxy): client and address.
    Request,
    /// A line of an application log: source and message.
    Message,
    /// A line that no format understood.
    Unparsed,
}

impl Kind {
    /// What `who` and `what` mean.
    #[inline]
    pub fn columns(self) -> [Column; 2] {
        if self == Kind::Request {
            [Column::Client, Column::Url]
        } else {
            [Column::Source, Column::Template]
        }
    }
}

/// Repeated texts of a record: each column has its own numbers and its own counters.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[repr(u8)]
pub enum Column {
    Client,
    Url,
    Source,
    Template,
    Agent,
    Host,
    Bot,
}

impl Column {
    pub const COUNT: usize = Column::Bot as usize + 1;
    pub const ALL: [Column; Column::COUNT] = [
        Column::Client,
        Column::Url,
        Column::Source,
        Column::Template,
        Column::Agent,
        Column::Host,
        Column::Bot,
    ];

    /// What the field is called in the filter and tabs.
    pub fn name(self) -> &'static str {
        match self {
            Column::Client => "client",
            Column::Url => "url",
            Column::Source => "source",
            Column::Template => "message",
            Column::Agent => "agent",
            Column::Host => "host",
            Column::Bot => "bot",
        }
    }
}

/// Bits of `Row::flags`: first the kinds of attacks in the order of the settings, then these.
pub const SCANNER: u16 = 1 << 13;
/// Not an attack by itself: only their number matters.
pub const LOGIN: u16 = 1 << 14;
/// A password is sent here: here a POST is suspicious by itself, and in an admin area only a refusal.
pub const FORM: u16 = 1 << 15;
pub const ATTACKS: u16 = LOGIN - 1;

#[derive(Clone, Copy, Debug)]
pub struct Row {
    pub offset: u64,
    pub time: i64,
    pub size: u64,
    pub len: u32,
    /// The client or the source of the message, see `Kind::columns`.
    pub who: u32,
    /// The address without the query or the template of the message.
    pub what: u32,
    pub agent: u32,
    pub host: u32,
    /// See `meaning::pack`.
    pub duration: u32,
    pub status: u16,
    pub flags: u16,
    pub bot: u16,
    /// The method of the request or the level of the message.
    pub verb: u8,
    pub kind: Kind,
}

const _: () = assert!(size_of::<Row>() <= 56);

impl Row {
    /// A record nothing is known about yet.
    pub fn new(offset: u64, len: usize, kind: Kind) -> Row {
        Row {
            offset,
            time: NO_TIME,
            size: NO_SIZE,
            len: len.min(u32::MAX as usize) as u32,
            who: 0,
            what: 0,
            agent: 0,
            host: 0,
            duration: NO_DURATION,
            status: 0,
            flags: 0,
            bot: 0,
            verb: 0,
            kind,
        }
    }

    #[inline]
    pub fn columns(&self) -> [(Column, u32); 5] {
        let [who, what] = self.kind.columns();
        [
            (who, self.who),
            (what, self.what),
            (Column::Agent, self.agent),
            (Column::Host, self.host),
            (Column::Bot, self.bot as u32),
        ]
    }

    /// The number of the value in the column; 0: there is none.
    #[inline]
    pub fn column(&self, column: Column) -> u32 {
        match column {
            Column::Agent => self.agent,
            Column::Host => self.host,
            Column::Bot => self.bot as u32,
            _ if self.kind == Kind::Unparsed => 0,
            _ if self.kind.columns()[0] == column => self.who,
            _ if self.kind.columns()[1] == column => self.what,
            _ => 0,
        }
    }

    pub fn method(&self) -> &'static str {
        if self.kind == Kind::Request {
            METHODS.get(self.verb as usize).copied().unwrap_or_default()
        } else {
            ""
        }
    }

    pub fn level(&self) -> &'static str {
        if self.kind == Kind::Message {
            crate::format::meaning::LEVELS[(self.verb & 7) as usize].1
        } else {
            ""
        }
    }

    #[inline]
    pub fn is_error(&self) -> bool {
        self.status >= 400 || self.kind == Kind::Message && self.verb >= Level::Error as u8
    }

    /// A login attempt: sending the form or a refusal. An opened login page is an ordinary user.
    #[inline]
    pub fn is_attempt(&self) -> bool {
        self.flags & LOGIN != 0
            && (self.flags & FORM != 0 && self.verb == POST && self.kind == Kind::Request
                || matches!(self.status, 401 | 403 | 429))
    }

    /// Extends a record of several lines to the end of this line.
    pub fn extend(&mut self, end: u64) -> bool {
        let len = end - self.offset;
        let fits = self.kind == Kind::Message && len <= u32::MAX as u64;
        if fits {
            self.len = len as u32;
        }
        fits
    }
}
