//! Type-level non-empty collection containers (`NonEmptyVec`, `NonEmptySet`).

use std::collections::BTreeSet;

use domain::DomainError;
use serde::{Deserialize, Serialize};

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
        let mut iter = items.into_iter();
        let head = iter.next().ok_or(DomainError::EmptyCollection)?;
        Ok(Self {
            head,
            tail: iter.collect(),
        })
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
        std::iter::once(&self.head).chain(self.tail.iter())
    }

    pub fn into_vec(self) -> Vec<T> {
        let mut out = Vec::with_capacity(self.tail.len().saturating_add(1));
        out.push(self.head);
        out.extend(self.tail);
        out
    }
}

fn deserialize_non_empty_btree_set<'de, D, T>(deserializer: D) -> Result<BTreeSet<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Ord + Deserialize<'de>,
{
    let inner = BTreeSet::<T>::deserialize(deserializer)?;
    if inner.is_empty() {
        Err(serde::de::Error::custom(DomainError::EmptyCollection))
    } else {
        Ok(inner)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NonEmptySet<T: Ord> {
    #[serde(
        deserialize_with = "deserialize_non_empty_btree_set",
        bound(deserialize = "T: Ord + Deserialize<'de>")
    )]
    inner: BTreeSet<T>,
}

impl<T: Ord> NonEmptySet<T> {
    pub fn singleton(value: T) -> Self {
        let mut inner = BTreeSet::new();
        inner.insert(value);
        Self { inner }
    }

    pub fn try_new(inner: BTreeSet<T>) -> Result<Self, DomainError> {
        if inner.is_empty() {
            Err(DomainError::EmptyCollection)
        } else {
            Ok(Self { inner })
        }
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
        self.inner.iter()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use domain::DomainError;

    use super::{NonEmptySet, NonEmptyVec};

    #[test]
    fn non_empty_collections_invariants() -> Result<(), DomainError> {
        assert_eq!(NonEmptyVec::<i32>::try_from_vec(Vec::new()), Err(DomainError::EmptyCollection));
        let list = NonEmptyVec::try_from_vec(vec![1, 2, 3])?;
        assert_eq!((list.head(), list.tail(), list.len()), (&1, [2, 3].as_slice(), 3));
        assert_eq!(list.iter().copied().collect::<Vec<_>>(), vec![1, 2, 3]);
        assert_eq!(list.into_vec(), vec![1, 2, 3]);

        assert_eq!(NonEmptySet::<i32>::try_new(BTreeSet::new()), Err(DomainError::EmptyCollection));
        assert!(serde_json::from_str::<NonEmptySet<i32>>(r#"{"inner":[]}"#).is_err());
        let decoded: Result<NonEmptySet<i32>, _> = serde_json::from_str(r#"{"inner":[2,1]}"#);
        assert!(decoded.is_ok());
        if let Ok(set) = decoded {
            assert_eq!(set.len(), 2);
            assert!(!set.is_empty());
            assert_eq!(set.iter().copied().collect::<Vec<_>>(), vec![1, 2]);
        }
        let mut set = NonEmptySet::try_new(BTreeSet::from([3, 1]))?;
        assert!(set.insert(2) && !set.insert(1) && set.contains(&2));
        assert_eq!(set.iter().copied().collect::<Vec<_>>(), vec![1, 2, 3]);
        Ok(())
    }
}
