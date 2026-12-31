//! An array of chunks: grows without moving what is already written. With millions of lines moving an ordinary `Vec`
//! would freeze the screen and double the memory for a while.

const BITS: usize = 16;
const SIZE: usize = 1 << BITS;

#[derive(Clone, Debug)]
pub struct Chunks<T>(Vec<Vec<T>>);

impl<T> Default for Chunks<T> {
    fn default() -> Self {
        Chunks(Vec::new())
    }
}

impl<T: Clone> Chunks<T> {
    pub fn len(&self) -> usize {
        self.0
            .last()
            .map_or(0, |last| (self.0.len() - 1) * SIZE + last.len())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    #[inline]
    pub fn get(&self, index: usize) -> Option<&T> {
        self.0.get(index >> BITS)?.get(index & (SIZE - 1))
    }

    #[inline]
    pub fn get_mut(&mut self, index: usize) -> Option<&mut T> {
        self.0.get_mut(index >> BITS)?.get_mut(index & (SIZE - 1))
    }

    pub fn push(&mut self, value: T) {
        match self.0.last_mut() {
            Some(last) if last.len() < SIZE => last.push(value),
            _ => self.0.push(vec![value]),
        }
    }

    /// Fills up to the length `len`.
    pub fn grow(&mut self, len: usize, value: T) {
        while self.len() < len {
            if self.0.last().is_none_or(|last| last.len() == SIZE) {
                self.0.push(Vec::new());
            }
            let full = (self.0.len() - 1) * SIZE;
            self.0
                .last_mut()
                .expect("it has just been added")
                .resize((len - full).min(SIZE), value.clone());
        }
    }

    /// The chunks and the number of the first element of each.
    pub fn parts(&self) -> impl Iterator<Item = (usize, &[T])> {
        self.0
            .iter()
            .enumerate()
            .map(|(at, part)| (at << BITS, part.as_slice()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_as_vec() {
        let (mut chunks, mut plain) = (Chunks::default(), Vec::new());
        for len in [1, 5, SIZE - 1, SIZE, SIZE + 1, SIZE * 3 + 7] {
            chunks.grow(len, len);
            plain.resize(len, len);
            chunks.push(0);
            plain.push(0);
            assert_eq!(chunks.len(), plain.len());
        }
        *chunks.get_mut(SIZE + 1).unwrap() = 77;
        plain[SIZE + 1] = 77;
        assert!(
            (0..plain.len()).all(|i| chunks.get(i) == Some(&plain[i]))
                && chunks.get(plain.len()).is_none()
        );
        assert_eq!(
            chunks
                .parts()
                .flat_map(|(_, part)| part.to_vec())
                .collect::<Vec<_>>(),
            plain
        );
        assert!(chunks.parts().all(|(at, part)| part[0] == plain[at]));
    }
}
