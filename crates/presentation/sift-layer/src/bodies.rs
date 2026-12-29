//! What a reader asks for about one message — its body, source, attachments, verdict, and a
//! save — and the hop that answers each (#258).

use std::sync::Arc;

use sift_app::attachment::{Attachment, Warning};
use sift_app::body::{Answer, Failure, Kind, Reconsidered, Request};
use sift_foundation::identity::LocalId;

use crate::Failed;
use crate::documents::{OpenDocument, hold_document, reconsider_documents};
use crate::layer::{Held, Layer};
use crate::post::{Task, post};
use crate::work::{BodySink, Job, Reply};

/// How a reader's request ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BodyAnswer<T> {
    Ready(T),
    /// The provider asked Sift to wait this long before asking again. **Not a failure to
    /// render**: the reader says it is waiting, and asks again after the delay.
    Throttled {
        retry_after_millis: u64,
    },
    /// It failed, or a newer request from the same reader superseded it.
    Failed,
}

impl<T> BodyAnswer<T> {
    /// A request that did not get what it asked for.
    fn without(result: Result<Answer, Failure>) -> Self {
        match result {
            Err(Failure::Throttled { retry_after_millis }) => {
                Self::Throttled { retry_after_millis }
            }
            Err(Failure::Failed(_)) | Ok(_) => Self::Failed,
        }
    }
}

/// A part written to the path its plan showed — NFR-53.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Saved {
    /// How many bytes.
    pub written: u64,
    /// FR-10's warning, now with what the content itself says.
    pub warning: Warning,
}

/// **Every request here answers once, on the shell's loop, with the ticket it returned.** It
/// waits for no provider and for no render: a body Sift does not hold is fetched on the worker
/// (#258), and every body is made into a document on the render lane (#492).
///
/// `reader` names who is asking. A newer request of one kind from the same reader supersedes an
/// older one, which is then answered [`BodyAnswer::Failed`] — so a reader whose selection moved
/// on discards an answer by its ticket. A save is never superseded: each is a file somebody
/// confirmed.
impl Layer {
    /// The rendered body — **post-sanitization**; a raw provider payload never reaches a shell.
    ///
    /// The document stays open until [`Layer::close_document`] revokes its token — D-28.
    ///
    /// # Errors
    /// The session is poisoned, and `answer` is never called.
    pub fn request_document(
        &self,
        reader: usize,
        message: LocalId,
        dark: bool,
        increased_contrast: bool,
        answer: impl FnOnce(u64, BodyAnswer<Arc<OpenDocument>>) + Send + 'static,
    ) -> Result<u64, Failed> {
        let kind = Kind::Document {
            dark,
            increased_contrast,
        };
        self.request_body(reader, message, kind, Reply::Document(Box::new(answer)))
    }

    /// FR-28's verdict on a message whose body opened before it was stored (#269).
    ///
    /// # Errors
    /// As [`Layer::request_document`].
    pub fn request_verdict(
        &self,
        reader: usize,
        message: LocalId,
        answer: impl FnOnce(u64, BodyAnswer<Reconsidered>) + Send + 'static,
    ) -> Result<u64, Failed> {
        let reply = Reply::Verdict(Box::new(answer));
        self.request_body(reader, message, Kind::Verdict, reply)
    }

    /// FR-9's raw source.
    ///
    /// # Errors
    /// As [`Layer::request_document`].
    pub fn request_source(
        &self,
        reader: usize,
        message: LocalId,
        answer: impl FnOnce(u64, BodyAnswer<String>) + Send + 'static,
    ) -> Result<u64, Failed> {
        self.request_body(
            reader,
            message,
            Kind::Source,
            Reply::Source(Box::new(answer)),
        )
    }

    /// FR-10's attachment list.
    ///
    /// # Errors
    /// As [`Layer::request_document`].
    pub fn request_attachments(
        &self,
        reader: usize,
        message: LocalId,
        answer: impl FnOnce(u64, BodyAnswer<Vec<Attachment>>) + Send + 'static,
    ) -> Result<u64, Failed> {
        let reply = Reply::Attachments(Box::new(answer));
        self.request_body(reader, message, Kind::Attachments, reply)
    }

    /// Fetch the bodies of `messages`, the likeliest first, before anybody opens one — D-73.
    /// They replace the ones asked for before, and none empties the set. Nothing is answered.
    ///
    /// # Errors
    /// The session is poisoned.
    pub fn fetch_ahead(&self, messages: &[LocalId]) -> Result<(), Failed> {
        let waiting = self.locked()?.app_mut().fetch_ahead(messages);
        if waiting {
            // Refused only once the layer is shutting down, when there is nothing to fetch for.
            let _ = self.dispatch(Job::Ahead);
        }
        Ok(())
    }

    /// Write the part a plan named to the path it showed — NFR-53. A plan is spent by the
    /// request.
    ///
    /// # Errors
    /// No such plan is held, or the session is poisoned.
    pub fn request_attachment_save(
        &self,
        reader: usize,
        plan: u64,
        answer: impl FnOnce(u64, BodyAnswer<Saved>) + Send + 'static,
    ) -> Result<u64, Failed> {
        let plan = self.plans.lock()?.remove(&plan).ok_or(Failed)?;
        request(
            self,
            reader,
            Reply::Save(Box::new(answer)),
            |app, ticket| app.request_save(ticket, plan),
        )
    }

    fn request_body(
        &self,
        reader: usize,
        message: LocalId,
        kind: Kind,
        reply: Reply,
    ) -> Result<u64, Failed> {
        request(self, reader, reply, |app, ticket| {
            app.request_body(Request {
                ticket,
                message,
                kind,
            })
        })
    }
}

/// Every request's one body — a read's or a save's: issue a ticket, supersede the reader's
/// older request of the same kind where the kind supersedes, and let `ask` answer it at once
/// or queue it for whoever has the account. `ask` says whether it queued.
///
/// **The session, then the sinks** — the order every path that takes both takes them in.
fn request(
    layer: &Layer,
    reader: usize,
    reply: Reply,
    ask: impl FnOnce(&mut sift_app::App, u64) -> bool,
) -> Result<u64, Failed> {
    // A document's body may be here already, and a provider is asked only where it is not.
    let job = match &reply {
        Reply::Document(_) => Job::Render,
        _ => Job::Bodies,
    };
    let (ticket, queued, answered) = {
        let mut session = layer.locked()?;
        let mut sinks = layer.bodies.lock()?;
        sinks.next += 1;
        let ticket = sinks.next;
        if reply.supersedes() {
            let key = (reader, reply.kind());
            if let Some(older) = sinks.current.insert(key, ticket) {
                // Still waiting, or a document anywhere: withdrawn, and answered as failed.
                // Anything else already being served: its answer is found stale at the hop.
                session.app_mut().withdraw_body(older);
            }
        }
        sinks.sinks.insert(ticket, BodySink { reader, reply });
        drop(sinks);
        let app = session.app_mut();
        let queued = ask(app, ticket);
        (ticket, queued, app.bodies_answered())
    };
    if queued && !layer.dispatch(job) {
        // Nothing will serve it, which happens only once the layer is shutting down.
        if let Ok(mut session) = layer.locked() {
            session.app_mut().withdraw_body(ticket);
        }
    }
    if answered || queued {
        // Posted rather than run: answering inside the call that asked would hand the shell a
        // callback from inside its own call, which is D-48's reentrancy. Where the request is
        // queued this hop only delivers the supersession it may have caused; the answer itself
        // is hopped by whoever serves it.
        post(layer, Task::Answered);
    }
    Ok(ticket)
}

/// One answer, decided under the locks and handed over with none held.
struct Ready {
    ticket: u64,
    sink: BodySink,
    result: Result<Answer, Failure>,
    message: LocalId,
}

/// Hand every body request's answer to the reader that asked — #258, on the shell's loop.
///
/// An answer to a ticket that is no longer its reader's newest is **stale**: the selection
/// moved on while it was fetched. Its document is revoked here rather than handed over, so no
/// token outlives a reader that never saw it, and the reader is answered with a failure it
/// discards. Every lock is let go of before a callback, for the reason
/// [`deliver`](crate::announce::deliver) gives.
pub(crate) fn deliver_bodies(layer: &Layer) {
    let replies: Vec<Ready> = {
        let Ok(mut session) = layer.locked() else {
            return;
        };
        let answered = session.app_mut().take_answered();
        if answered.is_empty() {
            return;
        }
        let Ok(mut sinks) = layer.bodies.lock() else {
            return;
        };
        let mut replies = Vec::with_capacity(answered.len());
        for answer in answered {
            let sink = sinks.sinks.remove(&answer.ticket);
            let current = sink.as_ref().is_some_and(|sink| {
                // A save is never stale: the file it wrote is there either way.
                if !sink.reply.supersedes() {
                    return true;
                }
                let key = (sink.reader, sink.reply.kind());
                let current = sinks.current.get(&key) == Some(&answer.ticket);
                if current {
                    sinks.current.remove(&key);
                }
                current
            });
            let result = match answer.result {
                Ok(Answer::Document(document)) if !current => {
                    session.app_mut().close_document(&document.token);
                    Err(Failure::Failed("superseded".to_owned()))
                }
                Ok(Answer::Document(document)) => {
                    // **What makes D-98's `OpenMessage` scope reachable**: every action scoped
                    // to an open message reads this.
                    session.app_mut().open_message = Some(answer.message);
                    Ok(Answer::Document(document))
                }
                Ok(_) if !current => Err(Failure::Failed("superseded".to_owned())),
                result => result,
            };
            // A sink is missing only for a ticket nobody holds — there is no one to answer.
            if let Some(sink) = sink {
                replies.push(Ready {
                    ticket: answer.ticket,
                    sink,
                    result,
                    message: answer.message,
                });
            }
        }
        replies
    };
    for reply in replies {
        answer_reader(layer, reply);
    }
}

/// One reader's answer, through the callback its kind takes.
fn answer_reader(layer: &Layer, reply: Ready) {
    let Ready {
        ticket,
        sink,
        result,
        message,
    } = reply;
    // An answer of another kind — which the queue never produces — is a failure.
    match (sink.reply, result) {
        (Reply::Document(answer), Ok(Answer::Document(document))) => {
            answer(
                ticket,
                hold_document(layer, message, *document)
                    .map_or(BodyAnswer::Failed, BodyAnswer::Ready),
            );
        }
        (Reply::Document(answer), other) => answer(ticket, BodyAnswer::without(other)),
        (Reply::Source(answer), Ok(Answer::Source(source))) => {
            answer(ticket, BodyAnswer::Ready(source));
        }
        (Reply::Source(answer), other) => answer(ticket, BodyAnswer::without(other)),
        (Reply::Attachments(answer), Ok(Answer::Attachments(listed))) => {
            answer(ticket, BodyAnswer::Ready(listed));
        }
        (Reply::Attachments(answer), other) => answer(ticket, BodyAnswer::without(other)),
        (Reply::Save(answer), Ok(Answer::Saved { written, warning })) => {
            answer(ticket, BodyAnswer::Ready(Saved { written, warning }));
        }
        (Reply::Save(answer), other) => answer(ticket, BodyAnswer::without(other)),
        (Reply::Verdict(answer), Ok(Answer::Reconsidered(reconsidered))) => {
            reconsider_documents(layer, message, &reconsidered);
            answer(ticket, BodyAnswer::Ready(reconsidered));
        }
        (Reply::Verdict(answer), other) => answer(ticket, BodyAnswer::without(other)),
    }
}

/// Serve every body request waiting for a provider, on the worker — #258. Each answer is hopped
/// to the shell's loop as it is made, by the hold itself.
pub(crate) fn serve_bodies(layer: &Layer) {
    sift_app::App::serve_bodies_held(&mut Held::new(layer), None);
    go_on_ahead(layer);
}

/// Render every document waiting for it, on the render lane — #492. Each answer is hopped to the
/// shell's loop as it is made.
pub(crate) fn render_bodies(layer: &Layer) {
    sift_app::App::serve_renders_held(&mut Held::new(layer));
    go_on_ahead(layer);
}

/// Fetch the messages either side of the one being read, on the worker — D-73, #492. It stops
/// for a reader's request, and whatever serves that one asks for the rest.
pub(crate) fn fetch_ahead_now(layer: &Layer) {
    sift_app::App::fetch_ahead_held(&mut Held::new(layer));
}

/// After a reader's request was served: go on with what was to be fetched ahead.
fn go_on_ahead(layer: &Layer) {
    let waiting = layer
        .session
        .lock()
        .is_ok_and(|session| session.app().ahead_waiting());
    if waiting {
        let _ = layer.dispatch(Job::Ahead);
    }
}

/// After a job that lent adapters: anything still waiting for one of them is served now.
pub(crate) fn serve_waiting(layer: &Layer) {
    let waiting = layer
        .session
        .lock()
        .is_ok_and(|session| session.app().bodies_pending());
    if waiting {
        let _ = layer.dispatch(Job::Bodies);
    }
}
