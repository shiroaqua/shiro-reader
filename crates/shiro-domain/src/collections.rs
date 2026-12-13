//! Type-level non-empty collection containers (`NonEmptyVec`, `NonEmptySet`).

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::DomainError;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NonEmptyVec<T> {
    head: T,
    tail: Vec<T>,
}

impl<T> NonEmptyVec<T> {
    pub fn new(head: T, tail: Vec<T>) -> Self {
        Self { head, tail }
    }

    pub fn singleton(head: T) -> Self {
        Self {
            head,
            tail: Vec::new(),
        }
    }

    pub fn try_from_vec(items: Vec<T>) -> Result<Self, DomainError> {
        let _ = items;
        todo!()
    }

    pub fn head(&self) -> &T {
        &self.head
    }

    pub fn tail(&self) -> &[T] {
        &self.tail
    }

    pub fn len(&self) -> usize {
        1 + self.tail.len()
    }

    pub fn is_empty(&self) -> bool {
        false
    }

    pub fn iter(&self) -> impl Iterator<Item = &T> {
        let _ = (&self.head, &self.tail);
        std::iter::from_fn(|| todo!())
    }

    pub fn into_vec(self) -> Vec<T> {
        let _ = (self.head, self.tail);
        todo!()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NonEmptySet<T: Ord> {
    inner: BTreeSet<T>,
}

impl<T: Ord> NonEmptySet<T> {
    pub fn singleton(value: T) -> Self {
        let mut inner = BTreeSet::new();
        inner.insert(value);
        Self { inner }
    }

    pub fn try_new(inner: BTreeSet<T>) -> Result<Self, DomainError> {
        let _ = inner;
        todo!()
    }

    pub fn insert(&mut self, value: T) -> bool {
        self.inner.insert(value)
    }

    pub fn contains(&self, value: &T) -> bool {
        self.inner.contains(value)
    }

    pub fn len(&self) -> usize {
        self.inner.len()
    }

    pub fn is_empty(&self) -> bool {
        false
    }

    pub fn iter(&self) -> impl Iterator<Item = &T> {
        let _ = &self.inner;
        std::iter::from_fn(|| todo!())
    }
}
