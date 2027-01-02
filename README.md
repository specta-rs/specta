<div align="center">
    <img height="150" src=".github/logo.png" alt="Specta Logo"></img>
    <h1>Specta</h1>
    <p><b>Easily export your Rust types to other languages</b></p>
    <a href="https://discord.com/invite/5M6fpszrry"><img src="https://img.shields.io/discord/1011665225809924136?style=flat-square" alt="Discord"></a>
    <a href="https://crates.io/crates/specta"><img src="https://img.shields.io/crates/d/specta?style=flat-square" alt="Crates.io"></a>
    <a href="https://crates.io/crates/specta"><img src="https://img.shields.io/crates/v/specta.svg?style=flat-square"
    alt="crates.io" /></a>
    <a href="https://docs.rs/specta"><img src="https://img.shields.io/badge/docs-latest-blue.svg?style=flat-square" alt="docs.rs" /></a>
    <a href="/LICENSE.md"><img src="https://img.shields.io/crates/l/specta?style=flat-square" alt="License"></a>
</div>

<br>

- **Derive and export**: add `#[derive(Type)]` and export your types to TypeScript, Swift, Go, Kotlin, Zod, OpenAPI and [more](#languages)
- **Runtime introspection**: `Type::definition` returns a `DataType` you can inspect at runtime, including for `impl Type` return types, which is how libraries like tauri-specta infer types from function signatures
- **One source of truth**: your frontend, app or API schema stays in sync with your Rust code
- **Serde-aware**: with [`specta-serde`](https://docs.rs/specta-serde), output follows your `#[serde(...)]` attributes
- **Format agnostic**: the core crate doesn't depend on Serde, so exporters can support other formats
- **Generics and references**: generic types stay generic where the target language supports it, and registering a type also registers every type it uses
- **Ecosystem support**: implements `Type` for types from popular crates like `chrono`, `uuid` and `serde_json`, behind feature flags

## Usage

```bash
cargo add specta --features derive
cargo add specta-serde specta-typescript
```

```rust
use serde::Serialize;
use specta::{Type, Types};
use specta_typescript::Typescript;

#[derive(Type, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct User {
    pub id: u32,
    pub display_name: String,
    pub email: Option<String>,
    pub role: Role,
}

#[derive(Type, Serialize)]
pub enum Role {
    Admin,
    Member,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Registering `User` also registers every type it references, like `Role`.
    let types = Types::default().register::<User>();

    Typescript::default().export_to("./bindings.ts", &types, specta_serde::Format)?;

    Ok(())
}
```

This writes `bindings.ts`:

```ts
export type Role = "Admin" | "Member";

export type User = {
  id: number;
  displayName: string;
  email?: string | null;
  role: Role;
};
```

Other exporters take the same `Types`, so exporting to Swift as well is one more
call: `Swift::default().export_to("./Types.swift", &types, specta_serde::Format)?`.

### Export every derived type

With the `collect` feature, `specta::collect()` returns every type that derives
`Type`, so you don't have to register each one. Use `#[specta(collect = false)]`
to leave a type out. It only finds non-generic types that are linked into the
binary, so libraries should register the types they export instead.

```toml
specta = { version = "2", features = ["derive", "collect"] }
```

```rust
use serde::Serialize;
use specta::Type;
use specta_typescript::Typescript;

#[derive(Type, Serialize)]
pub struct User {
    pub id: u32,
}

#[derive(Type, Serialize)]
#[specta(collect = false)]
pub struct Internal {
    field: String,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let types = specta::collect();

    Typescript::default().export_to("./bindings.ts", &types, specta_serde::Format)?;

    Ok(())
}
```

See [docs.rs/specta](https://docs.rs/specta) for the full API.

## Languages

| Language    | Status                                                                       | Crate                                                    |
| ----------- | ---------------------------------------------------------------------------- | -------------------------------------------------------- |
| TypeScript  | ![Stable](https://img.shields.io/badge/Stable-brightgreen?style=flat-square) | [`specta-typescript`](https://docs.rs/specta-typescript) |
| Swift       | ![Stable](https://img.shields.io/badge/Stable-brightgreen?style=flat-square) | [`specta-swift`](https://docs.rs/specta-swift)           |
| C#          | ![Preview](https://img.shields.io/badge/Preview-orange?style=flat-square)    | [`specta-csharp`](https://docs.rs/specta-csharp)         |
| Effect      | ![Preview](https://img.shields.io/badge/Preview-orange?style=flat-square)    | [`specta-effect`](https://docs.rs/specta-effect)         |
| Elm         | ![Preview](https://img.shields.io/badge/Preview-orange?style=flat-square)    | [`specta-elm`](https://docs.rs/specta-elm)               |
| Go          | ![Preview](https://img.shields.io/badge/Preview-orange?style=flat-square)    | [`specta-go`](https://docs.rs/specta-go)                 |
| Java        | ![Preview](https://img.shields.io/badge/Preview-orange?style=flat-square)    | [`specta-java`](https://docs.rs/specta-java)             |
| JSON Schema | ![Preview](https://img.shields.io/badge/Preview-orange?style=flat-square)    | [`specta-jsonschema`](https://docs.rs/specta-jsonschema) |
| Kotlin      | ![Preview](https://img.shields.io/badge/Preview-orange?style=flat-square)    | [`specta-kotlin`](https://docs.rs/specta-kotlin)         |
| OpenAPI     | ![Preview](https://img.shields.io/badge/Preview-orange?style=flat-square)    | [`specta-openapi`](https://docs.rs/specta-openapi)       |
| Python      | ![Preview](https://img.shields.io/badge/Preview-orange?style=flat-square)    | [`specta-python`](https://docs.rs/specta-python)         |
| ReScript    | ![Preview](https://img.shields.io/badge/Preview-orange?style=flat-square)    | [`specta-rescript`](https://docs.rs/specta-rescript)     |
| Rust        | ![Preview](https://img.shields.io/badge/Preview-orange?style=flat-square)    | [`specta-rust`](https://docs.rs/specta-rust)             |
| Valibot     | ![Preview](https://img.shields.io/badge/Preview-orange?style=flat-square)    | [`specta-valibot`](https://docs.rs/specta-valibot)       |
| Zod         | ![Preview](https://img.shields.io/badge/Preview-orange?style=flat-square)    | [`specta-zod`](https://docs.rs/specta-zod)               |

Preview exporters haven't seen much real-world use yet, but are still official supported and tested. We would love you to try them and file issues/PRs to improve them if your more familiar with the language.

## Ecosystem

Libraries built on Specta:

- [tauri-specta](https://github.com/specta-rs/tauri-specta) - Typesafe Tauri commands and events
- [rspc](https://github.com/specta-rs/rspc) - Typesafe RPC server with a generated TypeScript client
- [TauRPC](https://github.com/MatsDK/TauRPC) - Typesafe IPC layer for Tauri applications
- [orpc-rs](https://github.com/ahonn/orpc-rs) - Rust implementation of [oRPC](https://orpc.dev) with first-class Tauri support
- [tauri-typed-ipc](https://github.com/johncarmack1984/tauri-typed-ipc) - Trait-based, typesafe Tauri IPC

[Tauri](https://github.com/tauri-apps/tauri) also has a `specta` feature that implements `Type` for its own types.

Specta is used in production by apps including
[Spacedrive](https://github.com/spacedriveapp/spacedrive),
[Handy](https://github.com/cjpais/Handy),
[Screenpipe](https://github.com/screenpipe/screenpipe),
[Firezone](https://github.com/firezone/firezone),
[Nuclear](https://github.com/nukeop/nuclear),
[NextAI Translator](https://github.com/nextai-translator/nextai-translator) and
[Proton Authenticator](https://github.com/ProtonMail/WebClients/tree/main/applications/authenticator).

## Motivation

This library was originally created to power the type exporting functionality of [rspc](https://rspc.dev),
but after building it we realized that it could be useful for other projects as well so we decided to move it into a dedicated library.

A huge thanks to [Brendonovich](https://github.com/brendonovich) for doing a heap of early development on this library.

## Contributing

See [CONTRIBUTORS.md](./CONTRIBUTORS.md) for how the workspace is laid out, how
to run the tests, and how releases are cut.
