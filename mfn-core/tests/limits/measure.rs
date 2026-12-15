use super::Check;
use proc_macro2::Span;
use syn::{ImplItem, Item};

pub(super) fn item(check: &mut Check, node: &Item) {
    let bounds = match node {
        Item::Fn(node) => Some((node.sig.fn_token.span, node.block.brace_token.span.close())),
        Item::Struct(node) => Some((
            node.struct_token.span,
            match &node.fields {
                syn::Fields::Named(fields) => fields.brace_token.span.close(),
                syn::Fields::Unnamed(fields) => fields.paren_token.span.close(),
                syn::Fields::Unit => node.semi_token.unwrap().span,
            },
        )),
        Item::Enum(node) => Some((node.enum_token.span, node.brace_token.span.close())),
        Item::Trait(node) => Some((node.trait_token.span, node.brace_token.span.close())),
        Item::Impl(node) => Some((node.impl_token.span, node.brace_token.span.close())),
        _ => None,
    };
    if let Some((start, end)) = bounds {
        definition(check, start, end);
    }
}

pub(super) fn method(check: &mut Check, node: &ImplItem) {
    if let ImplItem::Fn(node) = node {
        definition(
            check,
            node.sig.fn_token.span,
            node.block.brace_token.span.close(),
        );
    }
}

fn definition(check: &mut Check, start: Span, end: Span) {
    let lines = end.end().line - start.start().line + 1;
    if lines > 50 {
        check.failures.push(format!(
            "{}:{}: definition is {lines} lines (limit 50)",
            check.path,
            start.start().line
        ));
    }
}
