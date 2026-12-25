//! What the shell's pointer points at: the layer, and the rows it was last lent.
//!
//! **Why the rows live here and not in the layer.** The layer answers in owned values, and a
//! shell reads borrowed ones: a `repr(C)` row cannot own a `String`, so what a row points into
//! has to outlive the call that returned it. D-66 gives the shell one rule — a table is valid
//! until the next call that fills it — and this is where that rule is kept, with every
//! `unsafe` it takes, so the layer needs none.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use sift_layer::model::{
    CacheReport, Cursor, Folder, MessageRow, Operator, Setting, Tag, TagNode, TokenCheck, Withheld,
};
use sift_layer::{Account, CountedSearch, Failed, Layer, OpenDocument, Provider, Queued};

use crate::entry::{
    SiftAccount, SiftCache, SiftFolder, SiftLink, SiftMessageRow, SiftProvider, SiftQueryOperator,
    SiftQueryToken, SiftQueued, SiftSavedSearch, SiftSetting, SiftSubsystemBytes, SiftTag,
    SiftTagNode, SiftWithheld, extend, extend_rows,
};
use crate::repr::{SiftRows, SiftStr};

/// The layer, and one table per call that lends rows.
#[derive(Debug)]
pub(crate) struct Handle {
    pub(crate) layer: Arc<Layer>,
    pub(crate) accounts: Table<Account, SiftAccount<'static>>,
    pub(crate) folders: Table<Folder, SiftFolder<'static>>,
    pub(crate) providers: Table<Provider, SiftProvider<'static>>,
    /// The last [`sift_callback_scheme`](crate::entry::sift_callback_scheme) answered with.
    pub(crate) scheme: Text,
    /// The authorization URL of the flow last begun.
    pub(crate) authorization_url: Text,
    pub(crate) same_mailbox: Text,
    pub(crate) settings: Table<(&'static Setting, String), SiftSetting<'static>>,
    pub(crate) account_setting: Text,
    pub(crate) queue: Table<Queued, SiftQueued<'static>>,
    pub(crate) memory: Table<(&'static str, i64), SiftSubsystemBytes<'static>>,
    pub(crate) caches: Table<CacheReport, SiftCache<'static>>,
    pub(crate) stages: Table<String, SiftStr<'static>>,
    pub(crate) tags: Table<Tag, SiftTag<'static>>,
    pub(crate) tag_tree: Table<TagNode, SiftTagNode<'static>>,
    pub(crate) saved: Table<CountedSearch, SiftSavedSearch<'static>>,
    pub(crate) query_operators: Table<(&'static Operator, String), SiftQueryOperator<'static>>,
    pub(crate) query_check: Table<TokenCheck, SiftQueryToken<'static>>,
    pub(crate) looked_up: Mutex<Option<MessageRow>>,
    pub(crate) thread: Table<MessageRow, SiftMessageRow<'static>>,
    pub(crate) search: Mutex<SearchResult>,
    /// What each open document's disclosures were lent as, by token, from the first call that
    /// asked until [`sift_close_document`](crate::entry::sift_close_document).
    pub(crate) documents: Mutex<BTreeMap<String, LentDocument>>,
    /// The path each unspent save plan was shown as.
    pub(crate) plan_paths: Mutex<BTreeMap<u64, String>>,
}

impl Handle {
    pub(crate) fn new(layer: Arc<Layer>) -> Self {
        Self {
            layer,
            accounts: Table::default(),
            folders: Table::default(),
            providers: Table::default(),
            scheme: Text::default(),
            authorization_url: Text::default(),
            same_mailbox: Text::default(),
            settings: Table::default(),
            account_setting: Text::default(),
            queue: Table::default(),
            memory: Table::default(),
            caches: Table::default(),
            stages: Table::default(),
            tags: Table::default(),
            tag_tree: Table::default(),
            saved: Table::default(),
            query_operators: Table::default(),
            query_check: Table::default(),
            looked_up: Mutex::default(),
            thread: Table::default(),
            search: Mutex::default(),
            documents: Mutex::default(),
            plan_paths: Mutex::default(),
        }
    }

    /// Lend one of an open document's disclosures.
    ///
    /// # Safety
    /// The rows are valid until the document is closed, which is the call that tells the shell
    /// to stop reading them.
    pub(crate) unsafe fn lend_document<R>(
        &self,
        open: Arc<OpenDocument>,
        rows: impl FnOnce(&mut LentDocument) -> &[R],
    ) -> Result<SiftRows<'static, R>, Failed> {
        let mut documents = self.documents.lock()?;
        let held = documents
            .entry(open.document.token.clone())
            // SAFETY: the rows and the document they borrow from are kept together.
            .or_insert_with(|| unsafe { LentDocument::of(open) });
        // SAFETY: the caller's obligation. The rows are never replaced, only removed.
        Ok(SiftRows::new(unsafe { extend_rows(rows(held)) }))
    }
}

/// Rows lent until the next call that fills the same table, with what they borrow from.
#[derive(Debug)]
pub(crate) struct Table<O, R>(Mutex<(Vec<R>, Vec<O>)>);

impl<O, R> Default for Table<O, R> {
    fn default() -> Self {
        Self(Mutex::new((Vec::new(), Vec::new())))
    }
}

impl<O: 'static, R: 'static> Table<O, R> {
    /// Replace the table with one row per value, and lend it.
    ///
    /// # Safety
    /// The rows are valid until this table is next filled, or the handle is freed. A shell is
    /// told so by every entry point that calls this.
    pub(crate) unsafe fn lend(
        &self,
        owned: Vec<O>,
        row: fn(&'static O) -> R,
    ) -> Result<SiftRows<'static, R>, Failed> {
        let mut table = self.0.lock()?;
        let (rows, held) = &mut *table;
        // The rows point into the values, so the old rows go before the values they borrow.
        rows.clear();
        *held = owned;
        // SAFETY: the values stay where they are until the next call here, which clears the
        // rows above before it replaces them.
        let held: &'static [O] = unsafe { extend_rows(held) };
        *rows = held.iter().map(row).collect();
        // SAFETY: the caller's obligation.
        Ok(SiftRows::new(unsafe { extend_rows(rows) }))
    }
}

/// A string lent until the next call that replaces it.
#[derive(Debug, Default)]
pub(crate) struct Text(Mutex<String>);

impl Text {
    /// Replace the string, and lend it.
    ///
    /// # Safety
    /// As [`Table::lend`].
    pub(crate) unsafe fn lend(&self, text: String) -> Result<SiftStr<'static>, Failed> {
        let mut held = self.0.lock()?;
        *held = text;
        // SAFETY: the caller's obligation.
        Ok(SiftStr::new(unsafe { extend(&held) }))
    }
}

/// One open document's disclosures, with the document they borrow from.
#[derive(Debug)]
pub(crate) struct LentDocument {
    /// FR-29's disclosure rows, built once because a `repr(C)` row cannot own a `String`.
    pub(crate) withheld: Vec<SiftWithheld<'static>>,
    /// D-90's display-versus-target pairs, held for the same reason.
    pub(crate) links: Vec<SiftLink<'static>>,
    /// Each different answer given about what the image proxy did not deliver, with the rows it
    /// was given as (D-135).
    undelivered: Vec<(Vec<SiftWithheld<'static>>, Vec<Withheld>)>,
    _document: Arc<OpenDocument>,
}

impl LentDocument {
    /// # Safety
    /// The rows must not outlive what is returned.
    pub(crate) unsafe fn of(open: Arc<OpenDocument>) -> Self {
        // SAFETY: the rows borrow from the document behind the `Arc`, which does not move and
        // is let go of after them.
        let withheld = open.document.withheld.iter();
        let withheld = withheld.map(|w| unsafe { SiftWithheld::of(w) }).collect();
        // SAFETY: as above.
        let links = open.document.links.iter();
        let links = links.map(|l| unsafe { SiftLink::of(l) }).collect();
        Self {
            withheld,
            links,
            undelivered: Vec::new(),
            _document: open,
        }
    }

    /// The rows for the images the proxy did not deliver.
    ///
    /// Added to what is held rather than put in its place, because a shell may still be reading
    /// an earlier answer. The same images for the same reasons are the same rows, so asking
    /// again keeps nothing more.
    pub(crate) fn undelivered(&mut self, missing: Vec<Withheld>) -> &[SiftWithheld<'static>] {
        fn says(w: &Withheld) -> [&str; 4] {
            [&w.element, &w.attribute, &w.displayed, &w.rule]
        }
        let known = self
            .undelivered
            .last()
            .is_some_and(|(_, last)| last.iter().map(says).eq(missing.iter().map(says)));
        if !known {
            // SAFETY: the rows borrow from `missing`, which is kept beside them and never
            // changed. Growing the list moves neither one's own allocation.
            let rows = missing
                .iter()
                .map(|w| unsafe { SiftWithheld::of(w) })
                .collect();
            self.undelivered.push((rows, missing));
        }
        self.undelivered.last().map_or(&[], |(rows, _)| rows)
    }
}

/// Both halves of FR-21, in the one table a shell draws.
#[derive(Debug, Default)]
pub(crate) struct SearchResult {
    pub(crate) owned: Vec<MessageRow>,
    pub(crate) rows: Vec<SiftMessageRow<'static>>,
    /// One per row, in the rows' order.
    pub(crate) sources: Vec<u32>,
    pub(crate) interpretation: String,
    pub(crate) caveats: String,
    pub(crate) delegable: u32,
    pub(crate) failed: u32,
    pub(crate) next: Option<Cursor>,
}
