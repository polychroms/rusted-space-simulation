#[cfg(not(target_arch = "wasm32"))]
pub use rayon::join;
#[cfg(not(target_arch = "wasm32"))]
pub use rayon::prelude::*;

#[cfg(target_arch = "wasm32")]
#[inline]
pub fn join<A, B, FA, FB>(a: FA, b: FB) -> (A, B)
where
    FA: FnOnce() -> A,
    FB: FnOnce() -> B,
{
    (a(), b())
}

#[cfg(target_arch = "wasm32")]
pub struct SeqParIter<I>(pub I);

#[cfg(target_arch = "wasm32")]
impl<I: Iterator> SeqParIter<I> {
    #[inline]
    pub fn enumerate(self) -> SeqParIter<std::iter::Enumerate<I>> {
        SeqParIter(self.0.enumerate())
    }

    #[inline]
    pub fn zip<J: IntoParallelIterator>(
        self,
        other: J,
    ) -> SeqParIter<std::iter::Zip<I, <J::Iter as SeqIntoIter>::Inner>>
    where
        J::Iter: SeqIntoIter,
    {
        SeqParIter(self.0.zip(other.into_par_iter().into_inner()))
    }

    #[inline]
    pub fn map<B, F: FnMut(I::Item) -> B>(self, f: F) -> SeqParIter<std::iter::Map<I, F>> {
        SeqParIter(self.0.map(f))
    }

    #[inline]
    pub fn filter_map<B, F: FnMut(I::Item) -> Option<B>>(
        self,
        f: F,
    ) -> SeqParIter<std::iter::FilterMap<I, F>> {
        SeqParIter(self.0.filter_map(f))
    }

    #[inline]
    pub fn for_each<F: FnMut(I::Item)>(self, f: F) {
        self.0.for_each(f);
    }

    #[inline]
    pub fn collect<C: FromIterator<I::Item>>(self) -> C {
        self.0.collect()
    }

    #[inline]
    pub fn reduce<ID, OP>(self, identity: ID, op: OP) -> I::Item
    where
        ID: Fn() -> I::Item,
        OP: FnMut(I::Item, I::Item) -> I::Item,
    {
        self.0.fold(identity(), op)
    }
}

#[cfg(target_arch = "wasm32")]
pub trait SeqIntoIter {
    type Inner: Iterator;
    fn into_inner(self) -> Self::Inner;
}

#[cfg(target_arch = "wasm32")]
impl<I: Iterator> SeqIntoIter for SeqParIter<I> {
    type Inner = I;
    #[inline]
    fn into_inner(self) -> Self::Inner {
        self.0
    }
}

#[cfg(target_arch = "wasm32")]
pub trait IntoParallelIterator {
    type Iter;
    fn into_par_iter(self) -> Self::Iter;
}

#[cfg(target_arch = "wasm32")]
impl IntoParallelIterator for std::ops::Range<usize> {
    type Iter = SeqParIter<Self>;
    #[inline]
    fn into_par_iter(self) -> Self::Iter {
        SeqParIter(self)
    }
}

#[cfg(target_arch = "wasm32")]
impl<I: Iterator> IntoParallelIterator for SeqParIter<I> {
    type Iter = Self;
    #[inline]
    fn into_par_iter(self) -> Self::Iter {
        self
    }
}

#[cfg(target_arch = "wasm32")]
pub trait ParSliceExt<T> {
    fn par_iter(&self) -> SeqParIter<std::slice::Iter<'_, T>>;
    fn par_iter_mut(&mut self) -> SeqParIter<std::slice::IterMut<'_, T>>;
    fn par_chunks_mut(&mut self, chunk_size: usize) -> SeqParIter<std::slice::ChunksMut<'_, T>>;
}

#[cfg(target_arch = "wasm32")]
impl<T> ParSliceExt<T> for [T] {
    #[inline]
    fn par_iter(&self) -> SeqParIter<std::slice::Iter<'_, T>> {
        SeqParIter(self.iter())
    }

    #[inline]
    fn par_iter_mut(&mut self) -> SeqParIter<std::slice::IterMut<'_, T>> {
        SeqParIter(self.iter_mut())
    }

    #[inline]
    fn par_chunks_mut(&mut self, chunk_size: usize) -> SeqParIter<std::slice::ChunksMut<'_, T>> {
        SeqParIter(self.chunks_mut(chunk_size))
    }
}
