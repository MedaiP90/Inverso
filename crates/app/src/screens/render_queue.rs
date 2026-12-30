//! Selects which render of an image view runs next. The screen starts the
//! render and handles its result.

/// The requests of one image view. At most one render runs, so fast changes do
/// not decode many images at the same time. At most one request waits.
#[derive(Debug)]
pub struct RenderQueue<R> {
    /// The last image that the user asked for.
    wanted: R,
    /// The request that waits for the running render.
    queued: Option<R>,
    running: Option<R>,
}

impl<R: Copy + PartialEq> RenderQueue<R> {
    /// Makes a queue in which `first` waits for its start.
    pub fn new(first: R) -> Self {
        Self {
            wanted: first,
            queued: Some(first),
            running: None,
        }
    }

    /// The last request, also if its render is complete.
    pub fn wanted(&self) -> R {
        self.wanted
    }

    pub fn running(&self) -> Option<R> {
        self.running
    }

    /// Asks for an image. An older waiting request is dropped. The request does
    /// not wait if the same one runs now.
    pub fn ask(&mut self, request: R) {
        self.wanted = request;
        self.queued = (self.running != Some(request)).then_some(request);
    }

    /// Asks for the wanted image again, because its source changed. It waits
    /// also if the same request runs now: that render uses the old source.
    pub fn ask_again(&mut self) {
        self.queued = Some(self.wanted);
    }

    /// Takes the waiting request and marks it as running. `None` if a render
    /// runs or no request waits.
    #[must_use = "the queue waits until the render of this request finishes"]
    pub fn take_next(&mut self) -> Option<R> {
        if self.running.is_some() {
            return None;
        }
        self.running = self.queued.take();
        self.running
    }

    /// Marks `request` as finished. A request that does not run changes nothing.
    pub fn finish(&mut self, request: R) {
        if self.running == Some(request) {
            self.running = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A queue in which the render of request 1 runs.
    fn running_queue() -> RenderQueue<u32> {
        let mut queue = RenderQueue::new(1);
        assert_eq!(queue.take_next(), Some(1));
        queue
    }

    #[test]
    fn only_one_render_runs_at_a_time() {
        let mut queue = running_queue();
        queue.ask(2);
        assert_eq!(queue.take_next(), None);
        assert_eq!(queue.running(), Some(1));

        queue.finish(1);

        assert_eq!(queue.take_next(), Some(2));
        assert_eq!(queue.running(), Some(2));
    }

    #[test]
    fn a_newer_request_replaces_the_waiting_one() {
        let mut queue = running_queue();
        queue.ask(2);
        queue.ask(3);
        assert_eq!(queue.wanted(), 3);

        queue.finish(1);
        assert_eq!(queue.take_next(), Some(3));
        queue.finish(3);

        assert_eq!(queue.take_next(), None);
    }

    #[test]
    fn a_request_equal_to_the_running_one_does_not_wait() {
        let mut queue = running_queue();
        queue.ask(2);
        queue.ask(1);

        queue.finish(1);

        assert_eq!(queue.take_next(), None, "request 2 is dropped too");
    }

    #[test]
    fn ask_again_waits_also_if_the_same_request_runs() {
        let mut queue = running_queue();
        queue.ask_again();

        queue.finish(1);

        assert_eq!(queue.take_next(), Some(1));
    }

    #[test]
    fn the_end_of_an_old_request_keeps_the_newer_running_one() {
        let mut queue = running_queue();
        queue.finish(1);
        queue.ask(2);
        assert_eq!(queue.take_next(), Some(2));

        queue.finish(1);

        assert_eq!(queue.running(), Some(2));
    }
}
