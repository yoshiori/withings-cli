use std::collections::VecDeque;
use std::fmt;

use serde::de::{self, DeserializeOwned, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value};

use crate::http::decode_value;
use crate::{Client, Error, Result};

/// A runaway `more` flag must not page forever: a list that still announces
/// more pages after this many ends with [`Error::InvalidResponse`].
pub(crate) const MAX_PAGES: usize = 100;

/// A lazily fetched, paginated list.
///
/// Nothing is requested until you call a method. Use
/// [`next`](Self::next) to walk item by item, [`next_page`](Self::next_page)
/// to get one response at a time, or [`all`](Self::all) to collect
/// everything. Withings marks a page that has a successor with `more` (a
/// boolean, or `1`) and `offset`; the next request repeats the parameters
/// with that `offset`. Each page's items are the array under the list key
/// (such as `series` or `activities`) of the response body.
///
/// The methods can be mixed freely and never skip or repeat an item: if
/// `next` has buffered the rest of a page, `next_page` first returns those
/// buffered items as a page of their own, without a request.
///
/// After a request or decoding error, calling again retries the same request.
/// The pager stops with [`Error::InvalidResponse`], and is finished
/// afterwards, if Withings announces more pages without an `offset`, answers
/// with the `offset` it was just sent, or still announces more pages after
/// 100 pages.
///
/// # Cancellation safety
///
/// [`next_page`](Self::next_page) and [`next`](Self::next) are cancellation
/// safe: the pager changes its state only after a response has arrived and
/// been decoded, so dropping the future (for example in `tokio::select!` or
/// on a timeout) loses and repeats nothing, and the next call requests the
/// same page again. [`all`](Self::all) consumes the pager, so dropping its
/// future discards everything it had collected.
#[must_use = "Pages is lazy and does nothing until next, next_page or all is awaited"]
pub struct Pages<T> {
    client: Client,
    service: String,
    action: String,
    params: Vec<(String, String)>,
    list_key: String,
    /// The `offset` to send with the next request; `None` for the first page.
    offset: Option<i64>,
    pages_fetched: usize,
    finished: bool,
    buffer: VecDeque<T>,
    /// An error detected before any request (such as an invalid service),
    /// returned by the first call.
    pending_error: Option<Error>,
}

/// One response of a paginated list.
#[derive(Debug, Clone)]
pub struct Page<T> {
    items: Vec<T>,
    next_offset: Option<i64>,
}

impl<T> Page<T> {
    /// The items in this page. May be empty even if more pages follow.
    pub fn items(&self) -> &[T] {
        &self.items
    }

    /// Consumes the page, returning its items.
    pub fn into_items(self) -> Vec<T> {
        self.items
    }

    /// The `offset` Withings returned for the next page, if one follows.
    pub fn next_offset(&self) -> Option<i64> {
        self.next_offset
    }
}

/// The paging fields of a list body; everything else stays in `rest`, where
/// the list key is looked up.
#[derive(Deserialize)]
struct PageBody {
    #[serde(default)]
    more: More,
    #[serde(default)]
    offset: Option<i64>,
    #[serde(flatten)]
    rest: Map<String, Value>,
}

/// `more` is a boolean in some services and `0` / `1` in others.
#[derive(Default)]
struct More(bool);

impl<'de> Deserialize<'de> for More {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        struct MoreVisitor;

        impl Visitor<'_> for MoreVisitor {
            type Value = More;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a boolean or an integer")
            }

            fn visit_bool<E: de::Error>(self, v: bool) -> std::result::Result<More, E> {
                Ok(More(v))
            }

            fn visit_i64<E: de::Error>(self, v: i64) -> std::result::Result<More, E> {
                Ok(More(v != 0))
            }

            fn visit_u64<E: de::Error>(self, v: u64) -> std::result::Result<More, E> {
                Ok(More(v != 0))
            }

            fn visit_unit<E: de::Error>(self) -> std::result::Result<More, E> {
                Ok(More(false))
            }
        }

        deserializer.deserialize_any(MoreVisitor)
    }
}

impl<T> Pages<T> {
    pub(crate) fn new(
        client: Client,
        service: &str,
        action: &str,
        params: Vec<(String, String)>,
        list_key: &str,
    ) -> Self {
        Self {
            client,
            service: service.to_owned(),
            action: action.to_owned(),
            params,
            list_key: list_key.to_owned(),
            offset: None,
            pages_fetched: 0,
            finished: false,
            buffer: VecDeque::new(),
            pending_error: None,
        }
    }

    pub(crate) fn failed(client: Client, error: Error) -> Self {
        let mut pages = Self::new(client, "", "", Vec::new(), "");
        pages.pending_error = Some(error);
        pages
    }

    fn finish_with(&mut self, message: String) -> Error {
        self.finished = true;
        Error::invalid_response(message)
    }
}

impl<T: DeserializeOwned> Pages<T> {
    /// Returns the next page, or `None` when the list is exhausted.
    ///
    /// Normally this is one request. If [`next`](Self::next) has buffered
    /// items, they are returned first as a page without a request; its
    /// [`next_offset`](Page::next_offset) is the offset of the page that will
    /// be requested next, if any.
    ///
    /// Cancellation safe (see [above](Self#cancellation-safety)).
    ///
    /// # Errors
    ///
    /// Any [error of a request](Error#errors-of-a-request); the next call
    /// retries the same request. [`Error::InvalidResponse`] if paging does
    /// not end (see [above](Self)); the pager is finished afterwards. For
    /// [`Raw::list`](crate::Raw::list), the first call returns
    /// [`Error::InvalidArgument`] for invalid arguments.
    pub async fn next_page(&mut self) -> Result<Option<Page<T>>> {
        if let Some(error) = self.pending_error.take() {
            return Err(error);
        }
        if !self.buffer.is_empty() {
            return Ok(Some(Page {
                items: self.buffer.drain(..).collect(),
                next_offset: (!self.finished).then_some(self.offset).flatten(),
            }));
        }
        if self.finished {
            return Ok(None);
        }
        if self.pages_fetched == MAX_PAGES {
            return Err(self.finish_with(format!(
                "Withings still announced more pages after {MAX_PAGES} pages, so paging was \
                 stopped to avoid an endless loop; ask for a shorter time range"
            )));
        }
        let mut params = self.params.clone();
        if let Some(offset) = self.offset {
            params.push(("offset".to_owned(), offset.to_string()));
        }
        let body: Value = self
            .client
            .call_json(&self.service, &self.action, &params)
            .await?;
        let page: PageBody = decode_value(body, "body")?;
        let mut rest = page.rest;
        let items: Vec<T> = match rest.remove(&self.list_key) {
            None | Some(Value::Null) => Vec::new(),
            Some(list) => decode_value(list, &format!("body.{}", self.list_key))?,
        };
        self.pages_fetched += 1;
        if !page.more.0 {
            self.finished = true;
            return Ok(Some(Page {
                items,
                next_offset: None,
            }));
        }
        let Some(next) = page.offset else {
            return Err(self.finish_with(
                "Withings announced more pages without an offset, so the next page cannot be \
                 requested; retry later, and report it if it persists"
                    .to_owned(),
            ));
        };
        if self.offset == Some(next) {
            return Err(self.finish_with(
                "Withings answered with the same offset that was just sent, so paging was \
                 stopped to avoid an endless loop; retry later, and report it if it persists"
                    .to_owned(),
            ));
        }
        self.offset = Some(next);
        Ok(Some(Page {
            items,
            next_offset: Some(next),
        }))
    }

    /// Returns the next item, fetching pages as needed, or `None` when the
    /// list is exhausted.
    ///
    /// Cancellation safe (see [above](Self#cancellation-safety)).
    ///
    /// # Errors
    ///
    /// As for [`next_page`](Self::next_page).
    pub async fn next(&mut self) -> Result<Option<T>> {
        loop {
            if let Some(item) = self.buffer.pop_front() {
                return Ok(Some(item));
            }
            match self.next_page().await? {
                Some(page) => self.buffer.extend(page.items),
                None => return Ok(None),
            }
        }
    }

    /// Fetches every remaining page and returns all items in order.
    ///
    /// Not cancellation safe: it consumes the pager, so dropping the future
    /// discards the items collected so far. Loop over
    /// [`next_page`](Self::next_page) to keep them.
    ///
    /// # Errors
    ///
    /// The first error [`next_page`](Self::next_page) returns; the items
    /// collected before it are discarded.
    pub async fn all(mut self) -> Result<Vec<T>> {
        let mut items: Vec<T> = self.buffer.drain(..).collect();
        while let Some(page) = self.next_page().await? {
            items.extend(page.items);
        }
        Ok(items)
    }
}

impl<T> fmt::Debug for Pages<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Pages")
            .field("service", &self.service)
            .field("action", &self.action)
            .field("list_key", &self.list_key)
            .field("offset", &self.offset)
            .field("pages_fetched", &self.pages_fetched)
            .field("finished", &self.finished)
            .field("buffered", &self.buffer.len())
            .finish_non_exhaustive()
    }
}
