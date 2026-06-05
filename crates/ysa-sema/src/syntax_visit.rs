use ysa_syntax as syntax;

pub(crate) trait SyntaxVisitor<'a> {
    fn visit_module(&mut self, module: &'a syntax::ModuleSyntax) {
        walk_module(self, module);
    }

    fn visit_item(&mut self, item: &'a syntax::ItemSyntax) {
        walk_item(self, item);
    }

    fn visit_struct_member(&mut self, member: &'a syntax::StructMemberSyntax) {
        walk_struct_member(self, member);
    }

    fn visit_proc(&mut self, _proc: &'a syntax::ProcSyntax) {}

    fn visit_const(&mut self, _item: &'a syntax::ConstSyntax) {}
}

pub(crate) fn walk_module<'a, V>(visitor: &mut V, module: &'a syntax::ModuleSyntax)
where
    V: SyntaxVisitor<'a> + ?Sized,
{
    for item in &module.items {
        visitor.visit_item(item);
    }
}

pub(crate) fn walk_item<'a, V>(visitor: &mut V, item: &'a syntax::ItemSyntax)
where
    V: SyntaxVisitor<'a> + ?Sized,
{
    match item {
        syntax::ItemSyntax::Struct(item) => {
            for member in &item.members {
                visitor.visit_struct_member(member);
            }
        }
        syntax::ItemSyntax::Const(item) => visitor.visit_const(item),
        syntax::ItemSyntax::Proc(proc) => visitor.visit_proc(proc),
        syntax::ItemSyntax::Directive(_)
        | syntax::ItemSyntax::Tag(_)
        | syntax::ItemSyntax::Error(_)
        | syntax::ItemSyntax::Protocol(_) => {}
    }
}

pub(crate) fn walk_struct_member<'a, V>(visitor: &mut V, member: &'a syntax::StructMemberSyntax)
where
    V: SyntaxVisitor<'a> + ?Sized,
{
    if let syntax::StructMemberSyntax::Item(item) = member {
        visitor.visit_item(item);
    }
}
