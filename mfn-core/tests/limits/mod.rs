mod measure;
use std::path::Path;
use syn::{
    visit::{self, Visit},
    Expr, ImplItem, Item,
};

struct Check {
    path: String,
    failures: Vec<String>,
    depth: usize,
}

pub fn check(path: &Path) -> Vec<String> {
    let source = std::fs::read_to_string(path).unwrap();
    let mut check = Check {
        path: path.display().to_string(),
        failures: vec![],
        depth: 0,
    };
    if source.lines().count() > 500 {
        check
            .failures
            .push(format!("{}: file exceeds 500 lines", check.path));
    }
    check.visit_file(&syn::parse_file(&source).unwrap());
    check.failures
}

impl<'ast> Visit<'ast> for Check {
    fn visit_item(&mut self, node: &'ast Item) {
        measure::item(self, node);
        visit::visit_item(self, node);
    }

    fn visit_impl_item(&mut self, node: &'ast ImplItem) {
        measure::method(self, node);
        visit::visit_impl_item(self, node);
    }

    fn visit_expr(&mut self, node: &'ast Expr) {
        let control = matches!(
            node,
            Expr::If(_) | Expr::ForLoop(_) | Expr::While(_) | Expr::Loop(_) | Expr::Match(_)
        );
        self.depth += usize::from(control);
        if self.depth > 3 {
            self.failures
                .push(format!("{}: control nesting exceeds 3", self.path));
        }
        visit::visit_expr(self, node);
        self.depth -= usize::from(control);
    }
}
