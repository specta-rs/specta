use specta::Type;

#[derive(Type)]
#[specta(bound = "T: Clone + Type", collect = false)]
struct CustomBound<T> {
    value: T,
}

#[derive(Type)]
#[specta(bound = "T: Clone + Type, U: std::fmt::Debug + Type", collect = false)]
struct MultiBound<T, U> {
    t: T,
    u: U,
}

#[derive(Type)]
#[specta(bound = "T: Clone + std::fmt::Debug + Type", collect = false)]
struct ComplexBound<T> {
    value: T,
}

#[derive(Type)]
#[specta(bound = "T: Type", collect = false)]
struct ExistingWhere<T>
where
    T: Clone,
{
    value: T,
}

#[derive(Type)]
#[specta(bound = "T: Clone + Type", collect = false)]
enum EnumWithBound<T> {
    Variant(T),
    Other,
}

#[derive(Type)]
#[specta(bound = "T: Type + 'static", collect = false)]
struct LifetimeBound<T> {
    value: T,
}

#[derive(Type)]
#[specta(bound = "T: Clone + Type", collect = false)]
struct RequiresClone<T> {
    value: T,
}

#[test]
fn custom_bound() {
    #[derive(Clone, Type)]
    #[specta(collect = false)]
    struct CloneAndType;

    let _: CustomBound<CloneAndType> = CustomBound {
        value: CloneAndType,
    };
}

#[test]
fn multi_bound() {
    #[derive(Clone, Debug, Type)]
    #[specta(collect = false)]
    struct AllTraits;

    let _: MultiBound<AllTraits, AllTraits> = MultiBound {
        t: AllTraits,
        u: AllTraits,
    };
}

#[test]
fn complex_bound() {
    #[derive(Clone, Debug, Type)]
    #[specta(collect = false)]
    struct AllTraits;

    let _: ComplexBound<AllTraits> = ComplexBound { value: AllTraits };
}

#[test]
fn existing_where() {
    #[derive(Clone, Type)]
    #[specta(collect = false)]
    struct BothTraits;

    let _: ExistingWhere<BothTraits> = ExistingWhere { value: BothTraits };
}

#[test]
fn enum_bound() {
    #[derive(Clone, Type)]
    #[specta(collect = false)]
    struct CloneAndType;

    let _: EnumWithBound<CloneAndType> = EnumWithBound::Other;
}

#[test]
fn lifetime_bound() {
    #[derive(Type)]
    #[specta(collect = false)]
    struct StaticType;

    let _: LifetimeBound<StaticType> = LifetimeBound { value: StaticType };
}

#[test]
fn requires_clone_bound() {
    #[derive(Clone, Type)]
    #[specta(collect = false)]
    struct CloneAndType;

    let _: RequiresClone<CloneAndType> = RequiresClone {
        value: CloneAndType,
    };
}

struct UnboundedWire<T>(std::marker::PhantomData<T>);

impl<T> Type for UnboundedWire<T> {
    fn definition(types: &mut specta::Types) -> specta::datatype::DataType {
        <String as Type>::definition(types)
    }
}

#[derive(Type)]
#[specta(bound = "", collect = false)]
struct NoInferredBound<T> {
    value: UnboundedWire<T>,
}

#[test]
fn empty_bound_disables_inferred_type_bounds() {
    struct NotType;

    let _ = specta::Types::default().register::<NoInferredBound<NotType>>();
}

#[derive(Type)]
#[specta(collect = false)]
struct LongGenericParamNames<T, Item, SixteenCharParam, SeventeenCharName> {
    a: T,
    b: Vec<Item>,
    c: Option<SixteenCharParam>,
    d: Vec<SeventeenCharName>,
}

#[test]
fn generic_placeholders_preserve_short_16byte_and_long_names() {
    let types = specta::Types::default().register::<LongGenericParamNames<u8, u16, u32, u64>>();
    let output = specta_typescript::Typescript::default()
        .export(&types, specta_serde::Format)
        .expect("export long generic param names");

    assert!(
        output.contains(
            "export type LongGenericParamNames<T, Item, SixteenCharParam, SeventeenCharName> = {\n\ta: T,\n\tb: Item[],\n\tc?: SixteenCharParam | null,\n\td: SeventeenCharName[],\n};"
        ),
        "{output}"
    );
}

#[derive(Type)]
#[specta(collect = false)]
struct BoundedBareParams<T: Clone, U>
where
    U: Send + Sync,
{
    a: T,
    b: U,
    c: Vec<u32>,
}

#[test]
fn bounded_bare_generic_params_export_generic_declaration() {
    let types = specta::Types::default().register::<BoundedBareParams<String, u32>>();
    let output = specta_typescript::Typescript::default()
        .export(&types, specta_serde::Format)
        .expect("export bounded bare params");

    assert!(
        output.contains(
            "export type BoundedBareParams<T, U> = {\n\ta: T,\n\tb: U,\n\tc: number[],\n};"
        ),
        "{output}"
    );
}

#[derive(Type)]
#[specta(collect = false)]
struct InlinePassthroughWrapper<T>(T);

#[derive(Type)]
#[specta(collect = false)]
struct InlinePassthroughNamed<T> {
    inner: T,
}

#[derive(Type)]
#[specta(collect = false)]
struct BoundedInlineWrappedVec<T: Send> {
    #[specta(inline)]
    b: InlinePassthroughWrapper<Vec<T>>,
}

#[derive(Type)]
#[specta(collect = false)]
struct BoundedInlineWrappedMap<T>
where
    T: Send,
{
    #[specta(inline)]
    b: InlinePassthroughNamed<std::collections::HashMap<String, T>>,
}

#[derive(Type)]
#[specta(collect = false)]
struct BoundedInlineWrappedArcVec<T: Send> {
    #[specta(inline)]
    b: InlinePassthroughWrapper<std::sync::Arc<Vec<T>>>,
}

#[derive(Type)]
#[specta(collect = false)]
struct BoundedMapWithVecKey<K: Send, V: Send> {
    m: std::collections::HashMap<Vec<K>, V>,
}

#[test]
fn bounded_inline_wrapped_passthrough_builtins_keep_generic_params() {
    let types = specta::Types::default()
        .register::<BoundedInlineWrappedVec<u8>>()
        .register::<BoundedInlineWrappedMap<u8>>()
        .register::<BoundedInlineWrappedArcVec<u8>>();
    let output = specta_typescript::Typescript::default()
        .export(&types, specta_serde::Format)
        .expect("export bounded inline wrapped builtins");

    assert!(
        output.contains("export type BoundedInlineWrappedVec<T> = {\n\tb: T[],\n};"),
        "{output}"
    );
    assert!(
        output.contains(
            "export type BoundedInlineWrappedMap<T> = {\n\tb: {\n\t\tinner: Partial<{ [key in string]: T }>,\n\t},\n};"
        ) || output.contains(
            "export type BoundedInlineWrappedMap<T> = {\n\tb: {\n\t\tinner: { [key in string]: T },\n\t},\n};"
        ),
        "{output}"
    );
    assert!(
        output.contains("export type BoundedInlineWrappedArcVec<T> = {\n\tb: T[],\n};"),
        "{output}"
    );

    // Also verify top-level `HashMap<Vec<K>, V>` keeps both generic parameters distinct.
    let map_types = specta::Types::default().register::<BoundedMapWithVecKey<String, u8>>();
    let ndt = map_types
        .iter_unsorted()
        .find(|ndt| ndt.name == "BoundedMapWithVecKey")
        .expect("BoundedMapWithVecKey registered");
    let Some(specta::datatype::DataType::Struct(s)) = &ndt.ty else {
        panic!("expected struct body");
    };
    let specta::datatype::Fields::Named(fields) = &s.fields else {
        panic!("expected named fields");
    };
    fn unwrap_inline(dt: &specta::datatype::DataType) -> &specta::datatype::DataType {
        match dt {
            specta::datatype::DataType::Reference(specta::datatype::Reference::Named(r)) => {
                match &r.inner {
                    specta::datatype::NamedReferenceType::Inline { dt, .. } => dt.as_ref(),
                    _ => dt,
                }
            }
            _ => dt,
        }
    }
    let specta::datatype::DataType::Map(map) =
        unwrap_inline(fields.fields[0].1.ty.as_ref().expect("field ty"))
    else {
        panic!("expected map field, got {:?}", fields.fields[0].1.ty);
    };
    assert!(
        matches!(
            unwrap_inline(map.key_ty()),
            specta::datatype::DataType::List(list)
                if matches!(&*list.ty, specta::datatype::DataType::Generic(g) if g.name() == "K")
        ),
        "expected Vec<K> map key, got {:?}",
        map.key_ty()
    );
    assert!(
        matches!(map.value_ty(), specta::datatype::DataType::Generic(g) if g.name() == "V"),
        "expected V map value, got {:?}",
        map.value_ty()
    );
}
