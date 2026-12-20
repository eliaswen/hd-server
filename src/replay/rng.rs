//! Signed xorshift used by the client. Each generator owns its own state.
#[derive(Clone, Copy, Debug)]
pub(super) struct LogicRandom(pub(super) i32);

impl LogicRandom {
    pub(super) fn draw(&mut self, bound: i32) -> i32 {
        if bound <= 0 {
            return 0;
        }
        self.step();
        self.0.wrapping_abs() % bound
    }
    pub(super) fn step(&mut self) {
        if self.0 == 0 {
            self.0 = -1;
        }
        self.0 ^= self.0.wrapping_shl(13);
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0.wrapping_shl(5);
    }
}
