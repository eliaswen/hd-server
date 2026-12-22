//! Signed xorshift used by the client. Each generator owns its own state.
#[derive(Clone, Copy, Debug)]
pub(super) struct LogicRandom {
    pub(super) state: i32,
    pub(super) draws: u64,
}

#[cfg(test)]
thread_local! {
    pub(super) static TEST_DRAWS: std::cell::RefCell<Option<Vec<i32>>> =
        const { std::cell::RefCell::new(None) };
}

impl LogicRandom {
    pub(super) fn new(state: i32) -> Self {
        Self { state, draws: 0 }
    }

    pub(super) fn draw(&mut self, bound: i32) -> i32 {
        #[cfg(test)]
        TEST_DRAWS.with(|draws| {
            if let Some(draws) = draws.borrow_mut().as_mut() {
                draws.push(bound);
            }
        });
        if bound <= 0 {
            return 0;
        }
        self.step();
        self.state.wrapping_abs() % bound
    }
    pub(super) fn step(&mut self) {
        if self.state == 0 {
            self.state = -1;
        }
        self.state ^= self.state.wrapping_shl(13);
        self.state ^= self.state >> 17;
        self.state ^= self.state.wrapping_shl(5);
        self.draws += 1;
    }
}
