//! Each thread collects messages independently. A session operation isolates its messages from the caller.

use std::cell::RefCell;

thread_local! {
    static MESSAGE_BUFFER: RefCell<Vec<String>> = RefCell::new(Vec::with_capacity(12));
}

/// Queues a message on the calling thread.
pub fn add_message(msg: String) {
    MESSAGE_BUFFER.with(|buffer| buffer.borrow_mut().push(msg));
}

/// Reads and returns all saved messages from the buffer.
pub fn read_messages() -> Vec<String> {
    MESSAGE_BUFFER.with(|buffer| buffer.borrow().clone())
}

/// Isolate one session operation from the caller's pre-existing UI messages.
/// No allocation is needed until the engine actually emits a message.
pub(crate) struct MessageScope {
    previous: Option<Vec<String>>,
}
impl MessageScope {
    pub(crate) fn new() -> Self {
        let previous = MESSAGE_BUFFER.with(|buffer| std::mem::take(&mut *buffer.borrow_mut()));
        Self {
            previous: Some(previous),
        }
    }
    pub(crate) fn finish(self) -> Vec<String> {
        MESSAGE_BUFFER.with(|buffer| std::mem::take(&mut *buffer.borrow_mut()))
    }
}
impl Drop for MessageScope {
    fn drop(&mut self) {
        MESSAGE_BUFFER.with(|buffer| {
            *buffer.borrow_mut() = self.previous.take().expect("one message scope owner")
        });
    }
}

#[cfg(feature = "mcp")]
pub(crate) fn discard_messages() {
    MESSAGE_BUFFER.with(|buffer| {
        *buffer.borrow_mut() = Vec::with_capacity(12);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_add_and_read_messages() {
        // Clear any existing messages in the buffer
        MESSAGE_BUFFER.with(|buffer| buffer.borrow_mut().clear());

        // Add messages to the buffer
        add_message("Message 1".to_string());
        add_message("Message 2".to_string());

        // Read messages and verify content
        let messages = read_messages();
        assert_eq!(
            messages,
            vec!["Message 1".to_string(), "Message 2".to_string()]
        );
    }

    #[test]
    fn test_empty_buffer() {
        // Clear any existing messages in the buffer
        MESSAGE_BUFFER.with(|buffer| buffer.borrow_mut().clear());

        // Read messages from an empty buffer and check if it's empty
        let messages = read_messages();
        assert!(messages.is_empty());
    }
}
