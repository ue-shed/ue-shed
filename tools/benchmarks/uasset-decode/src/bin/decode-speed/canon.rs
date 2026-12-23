//! The writer interface of `canonical-dump`, folding every value into one number instead of writing
//! it. With it the dump's own walk visits all that was decoded, at a cost of a few instructions for
//! each value. `blood/speed/canon.blood` folds the same way, so both parsers must reach one number.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::marker::PhantomData;

const FACTOR: u64 = 0x9e37_79b9_7f4a_7c15;

pub trait Encode {
    fn encode(&self, canon: &mut Canon<'_>);
}

#[derive(Default)]
pub struct Canon<'a> {
    sum: u64,
    /// The dump's writer borrows its output, and the shared walk names that lifetime.
    writer: PhantomData<&'a ()>,
}

impl Canon<'_> {
    pub fn sum(&self) -> u64 {
        self.sum
    }

    #[inline]
    pub fn fold(&mut self, value: u64) {
        let mixed = (self.sum ^ value).wrapping_mul(FACTOR);
        self.sum = mixed ^ (mixed >> 32);
    }

    #[inline]
    pub fn array(&mut self, contents: impl FnOnce(&mut Self)) {
        self.fold(u64::from(b'['));
        contents(self);
        self.fold(u64::from(b']'));
    }

    #[inline]
    pub fn null(&mut self) {
        self.fold(u64::from(b'n'));
    }

    /// The length, then the bytes in groups of eight, the last one filled up with zeros.
    #[inline]
    pub fn string(&mut self, value: &str) {
        let (groups, rest) = value.as_bytes().as_chunks::<8>();
        self.fold(value.len() as u64);
        for group in groups {
            self.fold(u64::from_le_bytes(*group));
        }
        if !rest.is_empty() {
            let mut last = [0; 8];
            last[..rest.len()].copy_from_slice(rest);
            self.fold(u64::from_le_bytes(last));
        }
    }

    #[inline]
    pub fn tag(&mut self, _family: &'static str, tag: &'static str) {
        self.string(tag);
    }

    #[inline]
    pub fn enter(&mut self, _field: &'static str) {}

    #[inline]
    pub fn list<'v, T: Encode + 'v>(&mut self, values: impl ExactSizeIterator<Item = &'v T>) {
        self.array(|canon| {
            for value in values {
                value.encode(canon);
            }
        });
    }
}

macro_rules! folded {
    ($($type:ty: $value:ident => $number:expr;)*) => {$(
        impl Encode for $type {
            #[inline]
            fn encode(&self, canon: &mut Canon<'_>) {
                let $value = *self;
                canon.fold($number);
            }
        }
    )*};
}
// Negative numbers are sign-extended, so the width they were stored in makes no difference.
folded! {
    u8: value => u64::from(value);
    u16: value => u64::from(value);
    u32: value => u64::from(value);
    u64: value => value;
    usize: value => value as u64;
    i8: value => i64::from(value) as u64;
    i32: value => i64::from(value) as u64;
    i64: value => value as u64;
    bool: value => u64::from(if value { b't' } else { b'f' });
    f32: value => u64::from(value.to_bits());
    f64: value => value.to_bits();
}

macro_rules! strings {
    ($($type:ty),*) => {$(
        impl Encode for $type {
            #[inline]
            fn encode(&self, canon: &mut Canon<'_>) {
                canon.string(self);
            }
        }
    )*};
}
strings!(str, String, Cow<'static, str>);

impl<T: Encode + ?Sized> Encode for &T {
    #[inline]
    fn encode(&self, canon: &mut Canon<'_>) {
        (**self).encode(canon);
    }
}

impl<T: Encode + ?Sized> Encode for Box<T> {
    #[inline]
    fn encode(&self, canon: &mut Canon<'_>) {
        (**self).encode(canon);
    }
}

impl<T: Encode> Encode for Option<T> {
    #[inline]
    fn encode(&self, canon: &mut Canon<'_>) {
        match self {
            Some(value) => value.encode(canon),
            None => canon.null(),
        }
    }
}

impl<T: Encode> Encode for Vec<T> {
    #[inline]
    fn encode(&self, canon: &mut Canon<'_>) {
        canon.list(self.iter());
    }
}

impl<T: Encode> Encode for BTreeMap<String, T> {
    fn encode(&self, canon: &mut Canon<'_>) {
        canon.array(|canon| {
            for (key, value) in self {
                canon.array(|canon| {
                    canon.string(key);
                    value.encode(canon);
                });
            }
        });
    }
}
