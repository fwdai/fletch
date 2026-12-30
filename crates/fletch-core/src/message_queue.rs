//! Mid-turn follow-up messages.
//!
//! When an agent is working, the user can still send follow-up messages. How
//! they're delivered depends on the provider:
//!
//! ```text
//!  user sends message
//!         │
//!         ▼
//!   ┌──────────────┐  busy = backend Activity/status (source of truth)
//!   │ agent busy?  │── no & queue empty ─▶ DeliverNow  (direct, new turn)
//!   └──────┬───────┘── no & queue full  ─▶ FlushNow    (coalesce leftovers + this)
//!         yes
//!          ▼
//!   ┌──────────────────┐
//!   │ injection mode?  │
//!   └──┬────────────┬──┘
//!   Live         AtTurnBoundary
//!     │               └──────────────▶ Enqueue (deliver at next turn boundary)
//!   tool-gate paused?
//!     │
//!   yes ─▶ Enqueue (can't write into a paused turn)
//!   no  ─▶ WriteLive (write into the running turn's stdin)
//! ```
//!
//! This module is **pure**: it owns the per-agent queue and the coalescing /
//! decision logic, but performs no I/O. The supervisor executes the chosen
//! [`Delivery`] (stdin write, DB persist, process spawn), and stores a copy
//! of an agent's queue after every change to it ([`MessageQueue::stored`]), so
//! what is held survives the app.

use std::collections::{HashMap, HashSet, VecDeque};

/// How a provider accepts a follow-up sent while a turn is in progress.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InjectionMode {
    /// Write into the running turn's open stdin immediately (claude managed).
    /// The CLI folds the message into the in-flight turn at its next inference
    /// boundary, so each live message stays its own transcript record.
    Live,
    /// Can't inject mid-turn (one-shot-per-turn processes with no live stdin):
    /// queue and deliver at the next turn boundary, coalesced into one prompt.
    /// All per-turn agents (codex/cursor/opencode/pi/antigravity).
    AtTurnBoundary,
}

/// One follow-up message the user sent. `text` + `attachments` are what get
/// coalesced. (Reasoning effort is session-level — read from the record on each
/// turn — so it no longer rides individual messages.)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingMsg {
    pub turn_id: String,
    pub text: String,
    pub attachments: Vec<String>,
}

/// What to do with a freshly-sent message. Pure decision — see
/// [`decide_delivery`]; the supervisor performs the matching I/O.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    /// Idle, nothing queued: deliver this message directly as a new turn
    /// (the pre-existing send path).
    DeliverNow,
    /// Idle but messages are queued (e.g. left over after a stop): enqueue this
    /// one, then flush the whole queue coalesced, now.
    FlushNow,
    /// Busy, provider supports live injection and isn't paused on a tool gate:
    /// write into the running turn.
    WriteLive,
    /// Busy (or Live but paused on a tool gate): hold for the next boundary.
    Enqueue,
}

/// Decide how a freshly-sent message should be handled. Pure over the four
/// inputs so the full matrix is unit-testable without spawning a process.
///
/// `busy` is the backend's runtime truth (the agent is Spawning/Running),
/// `tool_gated` is true when the managed session is paused on a held
/// permission prompt, and `queue_nonempty` reflects leftovers (typically from
/// a prior stop that kept the queue).
pub fn decide_delivery(
    busy: bool,
    mode: InjectionMode,
    tool_gated: bool,
    queue_nonempty: bool,
) -> Delivery {
    match (busy, mode, tool_gated) {
        (false, _, _) if queue_nonempty => Delivery::FlushNow,
        (false, _, _) => Delivery::DeliverNow,
        (true, InjectionMode::Live, false) => Delivery::WriteLive,
        (true, _, _) => Delivery::Enqueue,
    }
}

/// What the durable mirror of one agent's queue holds: see
/// [`MessageQueue::stored`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StoredQueue {
    pub parked: bool,
    pub messages: Vec<PendingMsg>,
}

/// In-memory per-agent FIFO of follow-up messages awaiting delivery. It is
/// the one record of what an agent is still owed: the database holds a copy
/// written from it after every change ([`Self::stored`]), never a second
/// account kept in step by hand.
#[derive(Default)]
pub struct MessageQueue {
    by_agent: HashMap<String, VecDeque<PendingMsg>>,
    /// The message taken for a delivery that has not been confirmed yet
    /// ([`Self::drain_coalesced`]). Still owed until it is, so still stored.
    in_flight: HashMap<String, PendingMsg>,
    /// Agents whose queued messages the user stopped ([`Self::park`]).
    parked: HashSet<String>,
}

impl MessageQueue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn enqueue(&mut self, agent_id: &str, msg: PendingMsg) {
        self.by_agent
            .entry(agent_id.to_string())
            .or_default()
            .push_back(msg);
    }

    /// Put a message back at the *front* of the queue: one whose delivery
    /// failed (raced with teardown/respawn), or one that was delivered and
    /// has to go out again. It stays ahead of anything queued since, so the
    /// original send order is preserved. If it is the message still in
    /// flight, this is where that delivery ends.
    pub fn requeue_front(&mut self, agent_id: &str, msg: PendingMsg) {
        if self
            .in_flight
            .get(agent_id)
            .is_some_and(|m| m.turn_id == msg.turn_id)
        {
            self.in_flight.remove(agent_id);
        }
        self.by_agent
            .entry(agent_id.to_string())
            .or_default()
            .push_front(msg);
    }

    /// The user stopped the agent: nothing in its queue goes out until they
    /// send again ([`Self::unpark`]), and a stop never sends on its own. The
    /// mark is the queue's, not that of whoever read the stop, so every
    /// boundary that would deliver (a turn's end, a process coming up, a
    /// second recovery of the same session, the app started again) finds the
    /// messages held. It covers what is put back after it too: a stopped
    /// turn returned to the queue is as stopped as one that was in it.
    pub fn park(&mut self, agent_id: &str) {
        self.parked.insert(agent_id.to_string());
    }

    /// The user sent again: what [`Self::park`] held goes out with it.
    pub fn unpark(&mut self, agent_id: &str) {
        self.parked.remove(agent_id);
    }

    /// Whether the user stopped the agent and has not sent since
    /// ([`Self::park`]): nothing of theirs may start until they do.
    pub fn is_stopped(&self, agent_id: &str) -> bool {
        self.parked.contains(agent_id)
    }

    /// Whether the agent has queued messages that wait for the user's next
    /// send.
    pub fn is_parked(&self, agent_id: &str) -> bool {
        self.is_stopped(agent_id) && !self.is_empty(agent_id)
    }

    pub fn is_empty(&self, agent_id: &str) -> bool {
        // `map_or(true, …)` rather than `is_none_or` to stay on the crate's
        // declared rust-version (1.77; `is_none_or` landed in 1.82).
        self.by_agent.get(agent_id).map_or(true, VecDeque::is_empty)
    }

    pub fn len(&self, agent_id: &str) -> usize {
        self.by_agent.get(agent_id).map_or(0, VecDeque::len)
    }

    /// The `turn_id`s currently queued for an agent, in FIFO order.
    pub fn turn_ids(&self, agent_id: &str) -> Vec<String> {
        self.by_agent
            .get(agent_id)
            .map_or_else(Vec::new, |q| q.iter().map(|m| m.turn_id.clone()).collect())
    }

    /// Take all queued messages for an agent for one delivery, coalesced into
    /// a single [`PendingMsg`]. `None` if nothing was queued. The message is
    /// in flight from here until the caller says how the delivery went:
    /// [`Self::delivered`], or [`Self::requeue_front`] with it.
    pub fn drain_coalesced(&mut self, agent_id: &str) -> Option<PendingMsg> {
        let q = self.by_agent.get_mut(agent_id)?;
        if q.is_empty() {
            return None;
        }
        let msgs: Vec<PendingMsg> = q.drain(..).collect();
        let coalesced = coalesce(msgs);
        self.in_flight
            .insert(agent_id.to_string(), coalesced.clone());
        Some(coalesced)
    }

    /// The message taken by [`Self::drain_coalesced`] reached the agent: it
    /// is a turn now, and no longer owed.
    pub fn delivered(&mut self, agent_id: &str) {
        self.in_flight.remove(agent_id);
    }

    /// Everything the agent is still owed, in the order it goes out: the
    /// message in flight, then the queue; and whether the user stopped it.
    /// This is what the durable mirror holds for the agent, whole
    /// (`WorkspaceManager::store_pending_messages`), so a restart brings the
    /// queue back as it was: same order, same text, still stopped.
    pub fn stored(&self, agent_id: &str) -> StoredQueue {
        let messages = self
            .in_flight
            .get(agent_id)
            .into_iter()
            .chain(self.by_agent.get(agent_id).into_iter().flatten())
            .cloned()
            .collect();
        StoredQueue {
            parked: self.is_parked(agent_id),
            messages,
        }
    }

    /// Drop every queued message for an agent (teardown / archive).
    pub fn clear(&mut self, agent_id: &str) {
        self.parked.remove(agent_id);
        self.in_flight.remove(agent_id);
        self.by_agent.remove(agent_id);
    }
}

/// Merge queued messages into one delivery:
/// - text: non-empty bodies newline-joined in send order,
/// - attachments: unioned, order-preserving, deduped,
/// - `turn_id`: taken from the LAST message — a real client-known id for the
///   coalesced row (CQ1-A).
///
/// A single queued message passes through untouched (no separators, no churn).
fn coalesce(msgs: Vec<PendingMsg>) -> PendingMsg {
    debug_assert!(!msgs.is_empty(), "coalesce called with no messages");
    if msgs.len() == 1 {
        return msgs.into_iter().next().expect("len checked");
    }
    let mut texts: Vec<&str> = Vec::new();
    let mut attachments: Vec<String> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    for m in &msgs {
        if !m.text.is_empty() {
            texts.push(&m.text);
        }
        for a in &m.attachments {
            if seen.insert(a.as_str()) {
                attachments.push(a.clone());
            }
        }
    }
    let last = msgs.last().expect("len > 1");
    PendingMsg {
        turn_id: last.turn_id.clone(),
        text: texts.join("\n\n"),
        attachments,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(turn_id: &str, text: &str, attachments: &[&str]) -> PendingMsg {
        PendingMsg {
            turn_id: turn_id.into(),
            text: text.into(),
            attachments: attachments.iter().map(|s| s.to_string()).collect(),
        }
    }

    // ── decide_delivery matrix ────────────────────────────────────────────

    #[test]
    fn idle_empty_queue_delivers_now() {
        for mode in [InjectionMode::Live, InjectionMode::AtTurnBoundary] {
            assert_eq!(
                decide_delivery(false, mode, false, false),
                Delivery::DeliverNow
            );
        }
    }

    #[test]
    fn idle_with_leftovers_flushes_now() {
        // Leftovers (e.g. after a stop) flush together with the new message.
        for mode in [InjectionMode::Live, InjectionMode::AtTurnBoundary] {
            assert_eq!(
                decide_delivery(false, mode, false, true),
                Delivery::FlushNow
            );
        }
    }

    #[test]
    fn busy_live_not_gated_writes_live() {
        assert_eq!(
            decide_delivery(true, InjectionMode::Live, false, false),
            Delivery::WriteLive
        );
    }

    #[test]
    fn busy_live_tool_gated_enqueues() {
        // Can't write into a turn paused on a permission prompt.
        assert_eq!(
            decide_delivery(true, InjectionMode::Live, true, false),
            Delivery::Enqueue
        );
    }

    #[test]
    fn busy_per_turn_always_enqueues() {
        for gated in [false, true] {
            for q in [false, true] {
                assert_eq!(
                    decide_delivery(true, InjectionMode::AtTurnBoundary, gated, q),
                    Delivery::Enqueue
                );
            }
        }
    }

    // ── queue FIFO + lifecycle ────────────────────────────────────────────

    #[test]
    fn enqueue_len_and_emptiness() {
        let mut q = MessageQueue::new();
        assert!(q.is_empty("a"));
        assert_eq!(q.len("a"), 0);
        q.enqueue("a", msg("t1", "hi", &[]));
        q.enqueue("a", msg("t2", "there", &[]));
        assert!(!q.is_empty("a"));
        assert_eq!(q.len("a"), 2);
        // isolation between agents
        assert!(q.is_empty("b"));
    }

    #[test]
    fn turn_ids_lists_queued_in_fifo_order() {
        let mut q = MessageQueue::new();
        assert!(q.turn_ids("a").is_empty());
        q.enqueue("a", msg("t1", "hi", &[]));
        q.enqueue("a", msg("t2", "there", &[]));
        assert_eq!(q.turn_ids("a"), vec!["t1".to_string(), "t2".to_string()]);
        // Draining empties it; the persisted-row cleanup then keeps nothing.
        q.drain_coalesced("a");
        assert!(q.turn_ids("a").is_empty());
    }

    #[test]
    fn drain_empty_is_none() {
        let mut q = MessageQueue::new();
        assert_eq!(q.drain_coalesced("a"), None);
    }

    #[test]
    fn drain_clears_the_queue() {
        let mut q = MessageQueue::new();
        q.enqueue("a", msg("t1", "hi", &[]));
        assert!(q.drain_coalesced("a").is_some());
        assert!(q.is_empty("a"));
        assert_eq!(q.drain_coalesced("a"), None);
    }

    #[test]
    fn requeue_front_keeps_failed_flush_ahead_of_newer_messages() {
        // A failed flush re-queues the coalesced batch; a message queued since
        // must not jump ahead of it.
        let mut q = MessageQueue::new();
        q.enqueue("a", msg("t-new", "queued after the failed flush", &[]));
        q.requeue_front("a", msg("t-coalesced", "first\n\nsecond", &[]));
        let out = q.drain_coalesced("a").unwrap();
        assert_eq!(out.text, "first\n\nsecond\n\nqueued after the failed flush");
    }

    /// A stop holds what is queued, across any number of looks at it, and
    /// what is put back after it, until the user sends again.
    #[test]
    fn a_stop_holds_the_queue_until_the_user_sends_again() {
        let mut q = MessageQueue::new();
        q.park("a");
        assert!(!q.is_parked("a"), "nothing queued, nothing held");
        q.requeue_front("a", msg("t0", "the stopped turn, put back", &[]));
        assert!(q.is_parked("a"), "put back after the stop, held by it");
        q.enqueue("a", msg("t1", "behind it", &[]));
        assert!(q.is_parked("a"), "still the stopped queue");

        q.unpark("a");
        assert!(!q.is_parked("a"));
        q.enqueue("a", msg("t2", "sent later", &[]));
        assert!(!q.is_parked("a"), "the stop ended with that send");
    }

    /// A message taken for delivery is owed until the delivery is confirmed:
    /// it stays in what is stored, ahead of anything queued meanwhile.
    #[test]
    fn a_message_in_flight_is_still_stored_until_delivered() {
        let mut q = MessageQueue::new();
        q.enqueue("a", msg("t1", "first", &[]));
        let taken = q.drain_coalesced("a").unwrap();
        q.enqueue("a", msg("t2", "sent meanwhile", &[]));
        assert_eq!(q.turn_ids("a"), ["t2"], "only t2 is queued");
        assert_eq!(
            q.stored("a").messages,
            [taken, msg("t2", "sent meanwhile", &[])]
        );

        q.delivered("a");
        assert_eq!(q.stored("a").messages, [msg("t2", "sent meanwhile", &[])]);
    }

    /// The coalesced message coming back, from a delivery that failed or one
    /// the agent could not use, is stored once, whole, at the front: not
    /// beside the copy in flight, and not as one of the messages it merged.
    #[test]
    fn a_message_put_back_is_stored_once_and_first() {
        let mut q = MessageQueue::new();
        q.enqueue("a", msg("t1", "first", &["/a.png"]));
        q.enqueue("a", msg("t2", "second", &["/b.png"]));
        let merged = q.drain_coalesced("a").unwrap();
        q.enqueue("a", msg("t3", "a correction", &[]));

        q.requeue_front("a", merged.clone());
        // The delivery's own bookkeeping, arriving after the put-back.
        q.delivered("a");

        let stored = q.stored("a").messages;
        assert_eq!(stored, [merged, msg("t3", "a correction", &[])]);
        assert_eq!(stored[0].turn_id, "t2");
        assert_eq!(stored[0].text, "first\n\nsecond");
        assert_eq!(stored[0].attachments, ["/a.png", "/b.png"]);
    }

    /// What is stored says whether the queue is stopped, and only while there
    /// is something in it to hold.
    #[test]
    fn the_stored_queue_carries_the_stop() {
        let mut q = MessageQueue::new();
        q.enqueue("a", msg("t1", "stopped", &[]));
        q.park("a");
        assert!(q.stored("a").parked);
        q.unpark("a");
        assert!(!q.stored("a").parked);
        q.park("a");
        q.clear("a");
        assert_eq!(q.stored("a"), StoredQueue::default());
    }

    #[test]
    fn clear_drops_messages() {
        let mut q = MessageQueue::new();
        q.enqueue("a", msg("t1", "hi", &[]));
        q.clear("a");
        assert!(q.is_empty("a"));
    }

    // ── coalescing ────────────────────────────────────────────────────────

    #[test]
    fn single_message_passes_through() {
        let mut q = MessageQueue::new();
        let m = msg("t1", "only", &["/a.txt"]);
        q.enqueue("a", m.clone());
        assert_eq!(q.drain_coalesced("a"), Some(m));
    }

    #[test]
    fn coalesce_joins_text_in_order() {
        let mut q = MessageQueue::new();
        q.enqueue("a", msg("t1", "first", &[]));
        q.enqueue("a", msg("t2", "second", &[]));
        q.enqueue("a", msg("t3", "third", &[]));
        let out = q.drain_coalesced("a").unwrap();
        assert_eq!(out.text, "first\n\nsecond\n\nthird");
    }

    #[test]
    fn coalesce_skips_empty_text_bodies() {
        // An attachment-only message contributes no text line.
        let mut q = MessageQueue::new();
        q.enqueue("a", msg("t1", "hello", &[]));
        q.enqueue("a", msg("t2", "", &["/img.png"]));
        let out = q.drain_coalesced("a").unwrap();
        assert_eq!(out.text, "hello");
        assert_eq!(out.attachments, vec!["/img.png".to_string()]);
    }

    #[test]
    fn coalesce_unions_attachments_dedup_preserving_order() {
        let mut q = MessageQueue::new();
        q.enqueue("a", msg("t1", "x", &["/a.txt", "/b.txt"]));
        q.enqueue("a", msg("t2", "y", &["/b.txt", "/c.txt"]));
        let out = q.drain_coalesced("a").unwrap();
        assert_eq!(
            out.attachments,
            vec![
                "/a.txt".to_string(),
                "/b.txt".to_string(),
                "/c.txt".to_string()
            ]
        );
    }

    #[test]
    fn coalesce_takes_last_turn_id() {
        // CQ1-A: the coalesced row carries the last message's turn_id.
        let mut q = MessageQueue::new();
        q.enqueue("a", msg("t1", "x", &[]));
        q.enqueue("a", msg("t2", "y", &[]));
        let out = q.drain_coalesced("a").unwrap();
        assert_eq!(out.turn_id, "t2");
    }
}
