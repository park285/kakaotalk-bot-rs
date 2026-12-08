use proc_macro2::TokenStream;
use quote::quote;
use syn::ext::IdentExt;
use syn::{
    Attribute, Data, DeriveInput, Error, Field, Fields, GenericArgument, PathArguments, Type,
    Variant,
};

struct VariantMeta {
    name: String,
    description: Option<String>,
}

struct ExpandedVariants {
    names: Vec<String>,
    list_entries: Vec<TokenStream>,
    match_arms: Vec<TokenStream>,
}

pub fn expand(input: &DeriveInput) -> Result<TokenStream, Error> {
    if !input.generics.params.is_empty() {
        return Err(Error::new_spanned(
            &input.generics,
            "BotCommand cannot be derived for generic enums",
        ));
    }
    let Data::Enum(data) = &input.data else {
        return Err(Error::new_spanned(
            input,
            "BotCommand can only be derived for enums",
        ));
    };
    let expanded = collect_variants(&input.ident, &data.variants)?;
    Ok(render_command_impl(&input.ident, &expanded))
}

fn collect_variants(
    enum_ident: &syn::Ident,
    variants: &syn::punctuated::Punctuated<Variant, syn::Token![,]>,
) -> Result<ExpandedVariants, Error> {
    let mut names = Vec::with_capacity(variants.len());
    let mut list_entries = Vec::with_capacity(variants.len());
    let mut match_arms = Vec::with_capacity(variants.len());

    for variant in variants {
        let meta = parse_variant_meta(variant)?;
        let cmd_name = &meta.name;
        if names.iter().any(|existing| existing == cmd_name) {
            return Err(Error::new_spanned(
                variant,
                format!("duplicate command name `{cmd_name}` in BotCommand enum"),
            ));
        }
        names.push(cmd_name.clone());
        list_entries.push(build_list_entry(cmd_name, meta.description.as_deref()));
        match_arms.push(build_match_arm(enum_ident, variant, cmd_name)?);
    }

    Ok(ExpandedVariants {
        names,
        list_entries,
        match_arms,
    })
}

fn render_command_impl(enum_ident: &syn::Ident, expanded: &ExpandedVariants) -> TokenStream {
    let metadata_methods = render_metadata_methods(&expanded.names, &expanded.list_entries);
    let parse_methods = render_parse_methods(&expanded.match_arms);
    quote! {
        impl #enum_ident {
            #metadata_methods
            #parse_methods
        }
    }
}

fn render_metadata_methods(names: &[String], list_entries: &[TokenStream]) -> TokenStream {
    quote! {
        pub const fn command_names() -> &'static [&'static str] {
            &[#(#names),*]
        }

        pub fn command_list(
        ) -> ::core::result::Result<
            ::kakaotalk_bot_framework::kakaotalk_bot::model::CommandList,
            ::kakaotalk_bot_framework::kakaotalk_bot::model::LimitError,
        > {
            ::kakaotalk_bot_framework::kakaotalk_bot::model::CommandList::try_from_vec(
                ::std::vec![#(#list_entries),*],
            )
        }
    }
}

fn render_parse_methods(match_arms: &[TokenStream]) -> TokenStream {
    quote! {
        pub fn from_parsed(
            parsed: &::kakaotalk_bot_framework::command::ParsedCommand,
        ) -> ::core::result::Result<
            Self,
            ::kakaotalk_bot_framework::command::CommandDecodeError,
        > {
            match parsed.name.as_str() {
                #(#match_arms)*
                other => ::core::result::Result::Err(
                    ::kakaotalk_bot_framework::command::CommandDecodeError::UnknownCommand {
                        name: ::std::string::String::from(other),
                    },
                ),
            }
        }

        pub fn parse_with(
            parser: &::kakaotalk_bot_framework::command::CommandParser,
            input: &str,
        ) -> ::core::result::Result<
            Self,
            ::kakaotalk_bot_framework::command::CommandDecodeError,
        > {
            let parsed = parser.parse(input)?;
            Self::from_parsed(&parsed)
        }
    }
}

fn parse_variant_meta(variant: &Variant) -> Result<VariantMeta, Error> {
    let mut name: Option<String> = None;
    let mut description: Option<String> = None;

    for attr in &variant.attrs {
        if attr.path().is_ident("command") {
            parse_command_attr(attr, &mut name, &mut description)?;
        }
    }

    let resolved_name = name.unwrap_or_else(|| variant.ident.unraw().to_string().to_lowercase());
    if resolved_name.is_empty() || resolved_name.chars().any(char::is_whitespace) {
        return Err(Error::new_spanned(
            variant,
            "command name must be non-empty and must not contain whitespace",
        ));
    }
    Ok(VariantMeta {
        name: resolved_name,
        description,
    })
}

fn parse_command_attr(
    attr: &Attribute,
    name: &mut Option<String>,
    description: &mut Option<String>,
) -> Result<(), Error> {
    attr.parse_nested_meta(|meta| {
        if meta.path.is_ident("name") {
            let value: syn::LitStr = meta.value()?.parse()?;
            *name = Some(value.value());
            return Ok(());
        }
        if meta.path.is_ident("description") {
            let value: syn::LitStr = meta.value()?.parse()?;
            *description = Some(value.value());
            return Ok(());
        }
        Err(meta.error("supported #[command(...)] keys are `name` and `description`"))
    })
}

fn build_list_entry(name: &str, description: Option<&str>) -> TokenStream {
    if let Some(desc) = description {
        quote! {
            ::kakaotalk_bot_framework::kakaotalk_bot::model::UtteranceRequest::new(
                #name,
                ::core::option::Option::Some(::std::string::String::from(#desc)),
            )
        }
    } else {
        quote! {
            ::kakaotalk_bot_framework::kakaotalk_bot::model::UtteranceRequest::new(
                #name,
                ::core::option::Option::None,
            )
        }
    }
}

fn build_match_arm(
    enum_ident: &syn::Ident,
    variant: &Variant,
    cmd_name: &str,
) -> Result<TokenStream, Error> {
    let var_ident = &variant.ident;
    match &variant.fields {
        Fields::Unit => Ok(quote! {
            #cmd_name => ::core::result::Result::Ok(#enum_ident::#var_ident),
        }),
        Fields::Unnamed(fields) => build_tuple_arm(enum_ident, variant, cmd_name, fields),
        Fields::Named(fields) => build_named_arm(enum_ident, variant, cmd_name, fields),
    }
}

fn build_tuple_arm(
    enum_ident: &syn::Ident,
    variant: &Variant,
    cmd_name: &str,
    fields: &syn::FieldsUnnamed,
) -> Result<TokenStream, Error> {
    if fields.unnamed.len() != 1 {
        return Err(Error::new_spanned(
            variant,
            "tuple variants in BotCommand must have exactly one field (rest arguments)",
        ));
    }
    let var_ident = &variant.ident;
    let field = &fields.unnamed[0];
    let expr = if is_option_type(&field.ty) {
        quote! {
            if parsed.raw_args.is_empty() {
                ::core::option::Option::None
            } else {
                ::core::option::Option::Some(
                    parsed.raw_args.parse().map_err(|err| {
                        ::kakaotalk_bot_framework::command::CommandDecodeError::InvalidArgument {
                            command: #cmd_name,
                            field: "0",
                            detail: ::std::string::ToString::to_string(&err),
                        }
                    })?,
                )
            }
        }
    } else {
        quote! {
            if parsed.raw_args.is_empty() {
                return ::core::result::Result::Err(
                    ::kakaotalk_bot_framework::command::CommandDecodeError::MissingArgument {
                        command: #cmd_name,
                        field: "0",
                    },
                );
            }
            parsed.raw_args.parse().map_err(|err| {
                ::kakaotalk_bot_framework::command::CommandDecodeError::InvalidArgument {
                    command: #cmd_name,
                    field: "0",
                    detail: ::std::string::ToString::to_string(&err),
                }
            })?
        }
    };
    Ok(quote! {
        #cmd_name => ::core::result::Result::Ok(#enum_ident::#var_ident({ #expr })),
    })
}

fn build_named_arm(
    enum_ident: &syn::Ident,
    variant: &Variant,
    cmd_name: &str,
    fields: &syn::FieldsNamed,
) -> Result<TokenStream, Error> {
    let var_ident = &variant.ident;
    let mut inits = Vec::with_capacity(fields.named.len());
    let mut seen_optional = false;
    for (idx, field) in fields.named.iter().enumerate() {
        let is_opt = is_option_type(&field.ty);
        if !is_opt && seen_optional {
            return Err(Error::new_spanned(
                field,
                "required positional field cannot follow an Option<T> field in BotCommand",
            ));
        }
        seen_optional |= is_opt;
        inits.push(build_named_field_init(cmd_name, idx, field)?);
    }
    Ok(quote! {
        #cmd_name => ::core::result::Result::Ok(#enum_ident::#var_ident {
            #(#inits),*
        }),
    })
}

fn build_named_field_init(cmd_name: &str, idx: usize, field: &Field) -> Result<TokenStream, Error> {
    let ident = field
        .ident
        .as_ref()
        .ok_or_else(|| Error::new_spanned(field, "expected named field"))?;
    let field_name = ident.unraw().to_string();
    if is_option_type(&field.ty) {
        return Ok(quote! {
            #ident: match parsed.args.get(#idx) {
                ::core::option::Option::Some(raw) => ::core::option::Option::Some(
                    raw.parse().map_err(|err| {
                        ::kakaotalk_bot_framework::command::CommandDecodeError::InvalidArgument {
                            command: #cmd_name,
                            field: #field_name,
                            detail: ::std::string::ToString::to_string(&err),
                        }
                    })?,
                ),
                ::core::option::Option::None => ::core::option::Option::None,
            }
        });
    }
    Ok(quote! {
        #ident: {
            let raw = parsed.args.get(#idx).ok_or(
                ::kakaotalk_bot_framework::command::CommandDecodeError::MissingArgument {
                    command: #cmd_name,
                    field: #field_name,
                },
            )?;
            raw.parse().map_err(|err| {
                ::kakaotalk_bot_framework::command::CommandDecodeError::InvalidArgument {
                    command: #cmd_name,
                    field: #field_name,
                    detail: ::std::string::ToString::to_string(&err),
                }
            })?
        }
    })
}

fn is_option_type(mut ty: &Type) -> bool {
    while let Type::Group(group) = ty {
        ty = &group.elem;
    }
    let Type::Path(type_path) = ty else {
        return false;
    };
    let Some(segment) = type_path.path.segments.last() else {
        return false;
    };
    if segment.ident != "Option" {
        return false;
    }
    matches!(
        &segment.arguments,
        PathArguments::AngleBracketed(args) if matches!(args.args.first(), Some(GenericArgument::Type(_)))
    )
}
