//! Port de `pi-tui/undo-stack.ts`: pilha genérica de snapshots clonados.

#[derive(Debug, Clone)]
pub struct UndoStack<S: Clone> {
    stack: Vec<S>,
}

impl<S: Clone> Default for UndoStack<S> {
    fn default() -> Self {
        Self { stack: Vec::new() }
    }
}

impl<S: Clone> UndoStack<S> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, snapshot: S) {
        // TS usa structuredClone na entrada; em Rust o chamador entrega um
        // snapshot já clonado (o tipo S é o snapshot, clonado pelo editor).
        self.stack.push(snapshot);
    }

    pub fn pop(&mut self) -> Option<S> {
        self.stack.pop()
    }

    pub fn peek(&self) -> Option<&S> {
        self.stack.last()
    }

    pub fn clear(&mut self) {
        self.stack.clear();
    }

    pub fn len(&self) -> usize {
        self.stack.len()
    }

    pub fn is_empty(&self) -> bool {
        self.stack.is_empty()
    }
}
