// The same RustFS and editor code runs under std for mkfs and fault tests.
pub struct Buffer<T: Copy, const N: usize>(Box<[T; N]>);
impl<T: Copy, const N: usize> Buffer<T, N> {
    pub fn filled(value: T) -> Result<Self, &'static str> {
        Ok(Self(
            vec![value; N]
                .into_boxed_slice()
                .try_into()
                .map_err(|_| "buffer length")?,
        ))
    }
}
impl<T: Copy, const N: usize> std::ops::Deref for Buffer<T, N> {
    type Target = [T; N];
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl<T: Copy, const N: usize> std::ops::DerefMut for Buffer<T, N> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}
