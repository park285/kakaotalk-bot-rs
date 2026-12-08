use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::ext::IdentExt;
use syn::{Error, FnArg, ItemFn, LitStr, Meta, Type};

pub fn expand(attr: TokenStream, function: &ItemFn) -> Result<TokenStream, Error> {
    validate_signature(function)?;
    let command_name = parse_command_name(attr, function)?;
    let param_ty = extract_param_type(function)?;
    let state_ty =
        quote! { <#param_ty as ::kakaotalk_bot_framework::context::ContextState>::State };
    let vis = &function.vis;
    let fn_ident = &function.sig.ident;
    let register_ident = format_ident!("register_{}", fn_ident.unraw());
    let name_ident = format_ident!("{}_command_name", fn_ident.unraw());

    Ok(quote! {
        #function

        #vis const fn #name_ident() -> &'static str {
            #command_name
        }

        #vis fn #register_ident(
            router: ::kakaotalk_bot_framework::router::Router<#state_ty>,
        ) -> ::core::result::Result<
            ::kakaotalk_bot_framework::router::Router<#state_ty>,
            ::kakaotalk_bot_framework::router::RouterError,
        > {
            router.command(#command_name, #fn_ident)
        }
    })
}

fn validate_signature(function: &ItemFn) -> Result<(), Error> {
    if function.sig.asyncness.is_none() {
        return Err(Error::new_spanned(
            &function.sig,
            "#[bot_command] requires an async fn handler",
        ));
    }
    if !function.sig.generics.params.is_empty() {
        return Err(Error::new_spanned(
            &function.sig.generics,
            "#[bot_command] does not support generic handler functions",
        ));
    }
    if function.sig.inputs.len() != 1 {
        return Err(Error::new_spanned(
            &function.sig.inputs,
            "#[bot_command] handler must take exactly one Context<S> parameter",
        ));
    }
    Ok(())
}

fn extract_param_type(function: &ItemFn) -> Result<&Type, Error> {
    let Some(FnArg::Typed(pat_ty)) = function.sig.inputs.first() else {
        return Err(Error::new_spanned(
            &function.sig.inputs,
            "#[bot_command] handler must take a typed Context<S> parameter",
        ));
    };
    Ok(pat_ty.ty.as_ref())
}

fn parse_command_name(attr: TokenStream, function: &ItemFn) -> Result<String, Error> {
    if attr.is_empty() {
        return Ok(function.sig.ident.unraw().to_string());
    }
    if let Ok(lit) = syn::parse2::<LitStr>(attr.clone()) {
        return validate_command_name(&lit);
    }
    let meta: Meta = syn::parse2(attr)?;
    if let Meta::NameValue(nv) = meta
        && nv.path.is_ident("name")
        && let syn::Expr::Lit(expr_lit) = nv.value
        && let syn::Lit::Str(lit) = expr_lit.lit
    {
        return validate_command_name(&lit);
    }
    Err(Error::new_spanned(
        &function.sig.ident,
        "expected #[bot_command(\"name\")] or #[bot_command(name = \"name\")]",
    ))
}

fn validate_command_name(lit: &LitStr) -> Result<String, Error> {
    let value = lit.value();
    if value.is_empty() || value.chars().any(char::is_whitespace) {
        return Err(Error::new_spanned(
            lit,
            "command name must be non-empty and must not contain whitespace",
        ));
    }
    Ok(value)
}
