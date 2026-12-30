-- Whether the user stopped the queue a pending message sits in.
--
-- A stop holds what is queued until the user sends again
-- (`MessageQueue::park`). The rows of a workspace's queue are rewritten
-- together from the in-memory queue (`store_pending_messages`), so every row
-- of one queue carries the same value; a queue read back with it set is
-- parked again, and nothing but a new message from the user delivers it.
ALTER TABLE pending_messages ADD COLUMN parked INTEGER NOT NULL DEFAULT 0;
