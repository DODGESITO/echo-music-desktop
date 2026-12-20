# Echo Music para Windows (versión Rust)

Rama `rust`: reescritura de Echo Music para PC en **Rust** con interfaz **Slint**, para gastar
mucha menos memoria que la versión Kotlin (rama `main`, la que está publicada).

El plan completo, por fases, está en [docs/plan-rust.md](docs/plan-rust.md).

## Estado

**2.0.0-beta.3:** las mismas funciones y el mismo diseño que la versión Kotlin 1.3.6, con los mismos datos de
`~/.echomusic`. Su instalador reemplaza a la 1.3.x y se actualiza solo. Ver `docs/plan-rust.md`.

| | Kotlin 1.3.6 | Rust (esta rama) |
|---|---|---|
| Memoria reproduciendo | varios cientos de MB | ~50–65 MB |
| Instalador | ~160 MB instalado | 17,8 MB |
| Arranque | varios segundos | 70–160 ms |

## Compilar

Requisitos: [Rust](https://rustup.rs) (toolchain `x86_64-pc-windows-msvc`) y las herramientas de
C++ de Visual Studio (Build Tools).

```powershell
cargo run --release -p echo-music
```

Si `cargo` no encuentra `link.exe` (Build Tools instaladas pero no registradas), usa el script que
carga el entorno de Visual Studio:

```powershell
scripts\cargo-msvc.cmd run --release -p echo-music
```

Instalador: `powershell -ExecutionPolicy Bypass -File scripts\build-msi.ps1 -Build -Wix <carpeta de WiX 3.11>`
deja `target\EchoMusic-<versión>.msi` y su `.sha256`.

Pruebas: `cargo test --workspace`. Pruebas contra YouTube real:
`cargo run -p ytmusic --example probe -- "canción"` y `cargo run -p audio --example play`.

## Estructura

| Carpeta | Qué hace |
|---|---|
| `crates/app` | Ventana y pantallas (Slint) |
| `crates/ytmusic` | Cliente de YouTube Music: sesión de invitado, búsqueda, audio |
| `crates/audio` | Reproduce el audio AAC mientras se descarga |
| `crates/updater` | Actualizaciones desde GitHub (MSI verificado con SHA-256) |
| `packaging` | Instalador MSI (WiX) |

## Licencia

GPL-3.0, igual que la versión Kotlin. Ver [LICENSE](LICENSE).
