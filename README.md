# Echo Music para Windows (versión Rust)

Rama `rust`: reescritura de Echo Music para PC en **Rust** con interfaz **Slint**, para gastar
mucha menos memoria que la versión Kotlin (rama `main`, la que está publicada).

El plan completo, por fases, está en [docs/plan-rust.md](docs/plan-rust.md).

## Estado

**Fases 0 y 1 listas:** buscar canciones en YouTube Music, reproducirlas mientras se descargan,
pausar, adelantar, volumen y pasar a la siguiente de la lista.

| | Kotlin 1.3.6 | Rust (esta rama) |
|---|---|---|
| Memoria reproduciendo | varios cientos de MB | ~48 MB |
| Tamaño del programa | ~160 MB instalado | ~15 MB |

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

Pruebas: `cargo test --workspace`. Pruebas contra YouTube real:
`cargo run -p ytmusic --example probe -- "canción"` y `cargo run -p audio --example play`.

## Estructura

| Carpeta | Qué hace |
|---|---|
| `crates/app` | Ventana y pantallas (Slint) |
| `crates/ytmusic` | Cliente de YouTube Music: sesión de invitado, búsqueda, audio |
| `crates/audio` | Reproduce el audio AAC mientras se descarga |

## Licencia

GPL-3.0, igual que la versión Kotlin. Ver [LICENSE](LICENSE).
