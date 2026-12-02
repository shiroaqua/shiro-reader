use proc_macro::TokenStream;
use quote::{ToTokens, format_ident, quote};
use syn::{Data, DeriveInput, Fields, parse_macro_input};

/// ORM-agnostic domain entity macro.
///
/// Generates:
/// - `<Entity>Fields`: `bitflags` bitmask covering each named field (up to 64 fields).
/// - `<Entity>Change<'a>`: `#[must_use]` dirty-field patch carrying a reference to the entity
///   and the modified `<Entity>Fields` bitmask.
/// - `<Entity>Inner`: owned plain data representation for zero-copy dismantling into DTOs and persistence records.
/// - `<Entity>::into_inner`: zero-copy conversion into `<Entity>Inner`.
///
/// # Compile-time invariants
///
/// Rejects enums:
/// ```compile_fail
/// use entity_derive::Entity;
///
/// #[derive(Entity)]
/// enum InvalidEnum {
///     A,
/// }
/// ```
///
/// Rejects unions:
/// ```compile_fail
/// use entity_derive::Entity;
///
/// #[derive(Entity)]
/// union InvalidUnion {
///     a: u32,
///     b: f32,
/// }
/// ```
///
/// Rejects tuple structs:
/// ```compile_fail
/// use entity_derive::Entity;
///
/// #[derive(Entity)]
/// struct InvalidTuple(u64);
/// ```
///
/// Rejects unit structs:
/// ```compile_fail
/// use entity_derive::Entity;
///
/// #[derive(Entity)]
/// struct InvalidUnit;
/// ```
///
/// Rejects structs without a `#[key]` field:
/// ```compile_fail
/// use entity_derive::Entity;
///
/// #[derive(Entity)]
/// struct MissingKey {
///     id: u64,
/// }
/// ```
///
/// Rejects structs with more than 64 fields:
/// ```compile_fail
/// use entity_derive::Entity;
///
/// #[derive(Entity)]
/// struct TooManyFields {
///     #[key] f0: u8, f1: u8, f2: u8, f3: u8, f4: u8, f5: u8, f6: u8, f7: u8,
///     f8: u8, f9: u8, f10: u8, f11: u8, f12: u8, f13: u8, f14: u8, f15: u8,
///     f16: u8, f17: u8, f18: u8, f19: u8, f20: u8, f21: u8, f22: u8, f23: u8,
///     f24: u8, f25: u8, f26: u8, f27: u8, f28: u8, f29: u8, f30: u8, f31: u8,
///     f32: u8, f33: u8, f34: u8, f35: u8, f36: u8, f37: u8, f38: u8, f39: u8,
///     f40: u8, f41: u8, f42: u8, f43: u8, f44: u8, f45: u8, f46: u8, f47: u8,
///     f48: u8, f49: u8, f50: u8, f51: u8, f52: u8, f53: u8, f54: u8, f55: u8,
///     f56: u8, f57: u8, f58: u8, f59: u8, f60: u8, f61: u8, f62: u8, f63: u8,
///     f64: u8,
/// }
/// ```
#[proc_macro_derive(Entity, attributes(key))]
pub fn derive_entity(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    match expand_entity(&input) {
        Ok(tokens) => tokens.into_token_stream().into(),
        Err(err) => err.to_compile_error().into(),
    }
}

fn expand_entity(input: &DeriveInput) -> syn::Result<impl ToTokens> {
    let Data::Struct(data) = &input.data else {
        return Err(syn::Error::new_spanned(
            &input.ident,
            "Entity requires a struct",
        ));
    };
    let Fields::Named(fields) = &data.fields else {
        return Err(syn::Error::new_spanned(
            &input.ident,
            "Entity requires named fields",
        ));
    };
    if fields.named.len() > 64 {
        return Err(syn::Error::new_spanned(
            &input.ident,
            "Entity supports at most 64 fields",
        ));
    }

    let has_key = fields
        .named
        .iter()
        .any(|field| field.attrs.iter().any(|attr| attr.path().is_ident("key")));
    if !has_key {
        return Err(syn::Error::new_spanned(
            &input.ident,
            "Entity requires at least one #[key] field",
        ));
    }

    let model_name = &input.ident;
    let flags_name = format_ident!("{}Fields", model_name);
    let change_name = format_ident!("{}Change", model_name);
    let inner_name = format_ident!("{}Inner", model_name);
    let visibility = &input.vis;

    let field_names: Vec<_> = fields
        .named
        .iter()
        .map(|field| field.ident.as_ref().expect("named field"))
        .collect();

    let inner_fields = fields.named.iter().map(|field| {
        let name = field.ident.as_ref().expect("named field");
        let ty = &field.ty;
        quote! { pub #name: #ty }
    });

    let constants = fields.named.iter().enumerate().map(|(index, field)| {
        let field_name = field.ident.as_ref().expect("named field");
        let const_name = format_ident!("{}", field_name.to_string().to_ascii_uppercase());
        let value = 1_u64 << index;
        quote! { const #const_name = #value; }
    });

    Ok(quote! {
        bitflags::bitflags! {
            #[derive(Debug, Clone, Copy, PartialEq, Eq)]
            #visibility struct #flags_name: u64 {
                #(#constants)*
            }
        }

        #[must_use]
        #[derive(Debug)]
        #visibility struct #change_name<'a> {
            entity: &'a #model_name,
            fields: #flags_name,
        }

        impl<'a> #change_name<'a> {
            pub const fn new(entity: &'a #model_name, fields: #flags_name) -> Self {
                Self { entity, fields }
            }

            pub const fn entity(&self) -> &'a #model_name {
                self.entity
            }

            pub const fn fields(&self) -> #flags_name {
                self.fields
            }

            pub const fn is_empty(&self) -> bool {
                self.fields.is_empty()
            }
        }

        #[derive(Debug, Clone)]
        #visibility struct #inner_name {
            #(#inner_fields,)*
        }

        impl #model_name {
            pub fn into_inner(self) -> #inner_name {
                let Self { #(#field_names),* } = self;
                #inner_name { #(#field_names),* }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use syn::{DeriveInput, parse_quote, parse_str};

    use super::*;

    fn expand_err(input: DeriveInput) -> String {
        match expand_entity(&input) {
            Ok(_) => panic!("expected expansion error"),
            Err(err) => err.to_string(),
        }
    }

    fn build_struct_with_fields(count: usize, with_key: bool) -> DeriveInput {
        let mut fields = String::new();
        for idx in 0..count {
            if idx == 0 && with_key {
                fields.push_str("#[key] ");
            }
            fields.push_str(&format!("f{idx}: u64, "));
        }
        parse_str(&format!("pub struct Generated {{ {fields} }}")).unwrap()
    }

    #[test]
    fn rejects_non_structs_and_unnamed_fields() {
        assert_eq!(
            expand_err(parse_quote! { enum SampleEnum { A, B } }),
            "Entity requires a struct"
        );
        assert_eq!(
            expand_err(parse_quote! { union SampleUnion { a: u32, b: u32 } }),
            "Entity requires a struct"
        );
        assert_eq!(
            expand_err(parse_quote! { struct SampleTuple(#[key] u64); }),
            "Entity requires named fields"
        );
        assert_eq!(
            expand_err(parse_quote! { struct SampleUnit; }),
            "Entity requires named fields"
        );
    }

    #[test]
    fn rejects_missing_key_and_more_than_64_fields() {
        assert_eq!(
            expand_err(build_struct_with_fields(2, false)),
            "Entity requires at least one #[key] field"
        );
        assert_eq!(
            expand_err(build_struct_with_fields(65, true)),
            "Entity supports at most 64 fields"
        );
    }

    #[test]
    fn expands_64_field_boundary_with_msb_flag_and_change_helpers() {
        let input = build_struct_with_fields(64, true);
        let rendered = expand_entity(&input)
            .expect("64 fields should succeed")
            .into_token_stream()
            .to_string();

        let msb = (1_u64 << 63).to_string();
        assert!(rendered.contains("const F0 = 1u64"));
        assert!(rendered.contains(&format!("const F63 = {msb}u64")));
        assert!(rendered.contains("pub struct GeneratedChange"));
        assert!(rendered.contains("pub const fn is_empty"));
        assert!(rendered.contains("pub struct GeneratedInner"));
    }
}
