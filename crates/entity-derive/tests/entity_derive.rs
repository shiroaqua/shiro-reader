use entity_derive::Entity;

mod bitflags {
    macro_rules! bitflags {
        (
            $(#[$meta:meta])*
            $vis:vis struct $Name:ident : $ty:ty {
                $(const $FLAG:ident = $val:expr;)*
            }
        ) => {
            $(#[$meta])*
            $vis struct $Name($ty);

            #[allow(dead_code)]
            impl $Name {
                $(pub const $FLAG: Self = Self($val);)*

                pub const fn empty() -> Self {
                    Self(0)
                }

                pub const fn bits(&self) -> $ty {
                    self.0
                }

                pub const fn is_empty(&self) -> bool {
                    self.0 == 0
                }
            }

            impl ::core::ops::BitOr for $Name {
                type Output = Self;

                fn bitor(self, rhs: Self) -> Self::Output {
                    Self(self.0 | rhs.0)
                }
            }
        };
    }

    pub(crate) use bitflags;
}

#[derive(Debug, PartialEq, Eq, Entity)]
pub struct SampleEntity {
    #[key]
    id: u64,
    title: String,
    active: bool,
}

#[derive(Debug, PartialEq, Eq, Entity)]
struct MaxBoundaryEntity {
    #[key]
    f0: u8,
    f1: u8,
    f2: u8,
    f3: u8,
    f4: u8,
    f5: u8,
    f6: u8,
    f7: u8,
    f8: u8,
    f9: u8,
    f10: u8,
    f11: u8,
    f12: u8,
    f13: u8,
    f14: u8,
    f15: u8,
    f16: u8,
    f17: u8,
    f18: u8,
    f19: u8,
    f20: u8,
    f21: u8,
    f22: u8,
    f23: u8,
    f24: u8,
    f25: u8,
    f26: u8,
    f27: u8,
    f28: u8,
    f29: u8,
    f30: u8,
    f31: u8,
    f32: u8,
    f33: u8,
    f34: u8,
    f35: u8,
    f36: u8,
    f37: u8,
    f38: u8,
    f39: u8,
    f40: u8,
    f41: u8,
    f42: u8,
    f43: u8,
    f44: u8,
    f45: u8,
    f46: u8,
    f47: u8,
    f48: u8,
    f49: u8,
    f50: u8,
    f51: u8,
    f52: u8,
    f53: u8,
    f54: u8,
    f55: u8,
    f56: u8,
    f57: u8,
    f58: u8,
    f59: u8,
    f60: u8,
    f61: u8,
    f62: u8,
    f63: u8,
}

#[test]
fn derived_entity_tracks_dirty_fields_is_empty_and_into_inner() {
    let sample = SampleEntity {
        id: 7,
        title: "Shiro".to_owned(),
        active: true,
    };

    let empty_change = SampleEntityChange::new(&sample, SampleEntityFields::empty());
    assert!(empty_change.is_empty());
    assert_eq!(empty_change.entity(), &sample);
    assert_eq!(empty_change.fields(), SampleEntityFields::empty());

    let dirty_flags = SampleEntityFields::TITLE | SampleEntityFields::ACTIVE;
    let dirty_change = SampleEntityChange::new(&sample, dirty_flags);
    assert!(!dirty_change.is_empty());
    assert_eq!(dirty_change.fields().bits(), (1_u64 << 1) | (1_u64 << 2));

    let inner = sample.into_inner();
    assert_eq!(inner.id, 7);
    assert_eq!(inner.title, "Shiro");
    assert!(inner.active);
}

#[test]
fn derived_entity_supports_64_fields_including_msb_bit() {
    let entity = MaxBoundaryEntity {
        f0: 1,
        f1: 0,
        f2: 0,
        f3: 0,
        f4: 0,
        f5: 0,
        f6: 0,
        f7: 0,
        f8: 0,
        f9: 0,
        f10: 0,
        f11: 0,
        f12: 0,
        f13: 0,
        f14: 0,
        f15: 0,
        f16: 0,
        f17: 0,
        f18: 0,
        f19: 0,
        f20: 0,
        f21: 0,
        f22: 0,
        f23: 0,
        f24: 0,
        f25: 0,
        f26: 0,
        f27: 0,
        f28: 0,
        f29: 0,
        f30: 0,
        f31: 0,
        f32: 0,
        f33: 0,
        f34: 0,
        f35: 0,
        f36: 0,
        f37: 0,
        f38: 0,
        f39: 0,
        f40: 0,
        f41: 0,
        f42: 0,
        f43: 0,
        f44: 0,
        f45: 0,
        f46: 0,
        f47: 0,
        f48: 0,
        f49: 0,
        f50: 0,
        f51: 0,
        f52: 0,
        f53: 0,
        f54: 0,
        f55: 0,
        f56: 0,
        f57: 0,
        f58: 0,
        f59: 0,
        f60: 0,
        f61: 0,
        f62: 0,
        f63: 255,
    };

    assert_eq!(MaxBoundaryEntityFields::F0.bits(), 1);
    assert_eq!(MaxBoundaryEntityFields::F63.bits(), 1_u64 << 63);

    let msb_change = MaxBoundaryEntityChange::new(&entity, MaxBoundaryEntityFields::F63);
    assert!(!msb_change.is_empty());
    assert_eq!(msb_change.fields().bits(), 1_u64 << 63);

    let inner = entity.into_inner();
    assert_eq!(inner.f0, 1);
    assert_eq!(inner.f63, 255);
}
