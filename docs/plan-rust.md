# Plan de trabajo: Echo Music para PC en Rust + Slint

Estado: **aprobado el 2026-12-10**. Fases 0 a 3 terminadas el 2026-12-10 y la 4 el 2026-12-14 (ver "Avance").

## Objetivo

Reescribir la app de Windows en Rust con interfaz Slint, con las mismas funciones que la versión
actual en Kotlin (1.3.6), pero con:

- **Mucha menos RAM.** Meta: menos de **100 MB** reproduciendo música (la actual usa varios cientos por la máquina virtual de Java).
- **Arranque más rápido** e **instalador más chico**: meta de ~15–25 MB, frente a los ~160 MB actuales.
- **Los mismos datos**: lee los mismos archivos de `~/.echomusic` (favoritos, historial, playlists, ajustes, cuenta, descargas, Echo Connect), así que al pasar de una a otra no se pierde nada.
- **Actualización sin reinstalar**: el instalador nuevo usará el mismo identificador de actualización, así que las PCs con la 1.3.x pasarán solas a la versión en Rust.

## Cómo se organiza el trabajo

- Nueva rama **`rust`** en `DODGESITO/echo-music-desktop`, con el proyecto Rust desde cero. Para portar, se consulta el código Kotlin, que sigue en `main`.
- `main` sigue siendo la versión publicada (Kotlin). Mientras dure la migración, solo recibe arreglos de errores.
- Cuando la versión Rust tenga las mismas funciones, se publica como **2.0.0** y pasa a ser la principal.
- Para compilar en esta PC se usa un script que carga el entorno de Visual Studio (`vcvars64`), porque las herramientas de C++ ya están instaladas pero Windows no las tiene registradas.

## Arquitectura

Un *workspace* de Cargo (varias librerías dentro de un mismo proyecto), con hilos de trabajo en vez de `tokio`, para gastar menos memoria:

| Parte | Qué hace | Librerías |
|---|---|---|
| `app` | Ventanas, pantallas y estado (Slint) | `slint` 1.19 |
| `ytmusic` | Cliente propio de YouTube Music: búsqueda, inicio, álbum, artista, playlist, siguiente, audio, cuenta. Se porta el nuestro, que ya funciona; no usamos `rustypipe` porque no se actualiza desde abril de 2025 | `ureq`, `serde_json` |
| `audio` | Reproduce el stream AAC (m4a) mientras se descarga, adelantar, volumen, ecualizador de 10 bandas, normalización, crossfade y velocidad | `symphonia`, `cpal`/`rodio`, `stream-download` |
| `store` | Lee y escribe los archivos actuales de `~/.echomusic`; la cookie, cifrada con DPAPI como hoy | `serde`, `windows` |
| `lyrics` | Letras sincronizadas (LRCLIB, BetterLyrics, KuGou, etc.), traducción y romanización | `ureq` |
| `winsys` | Bandeja, panel multimedia de Windows (SMTC), teclas multimedia, instancia única, inicio con Windows, botones de la barra de tareas | `tray-icon`, `souvlaki`/`windows`, `global-hotkey` |
| `connect` | Echo Connect con el celular, con la misma seguridad que en la 1.3.6 | `mdns-sd`, `tiny_http` |
| `updater` | Actualización automática por MSI con comprobación SHA-256 (la lógica ya corregida en la 1.3.5), y guarda el instalador para que Windows pueda reparar | `ureq`, `sha2` |
| video (opcional) | Canvas y modo video | `libmpv2` (se carga solo si se usa) |

## Fases

Las estimaciones son en **sesiones de trabajo** como las de estos días. Son aproximadas.

### Fase 0: Base (1 sesión)
- Rama `rust`, *workspace*, licencia GPL-3.0 y README.
- Script de compilación para Windows y compilación automática en GitHub Actions.
- Ventana Slint vacía con el tema actual (colores, tipografía, barra lateral).

### Fase 1: Primer hito, buscar y reproducir (2–3 sesiones)
- Sesión de invitado de YouTube (*visitorData*), búsqueda de canciones y respuesta del reproductor (cliente VISIONOS, como hoy), y como respaldo `yt-dlp` si está instalado.
- Motor de audio: reproducir mientras descarga, pausa, adelantar y volumen.
- Barra del reproductor y una cola básica.
- **Criterio de listo:** buscar una canción, reproducirla, adelantarla y medir menos de 100 MB de RAM.

### Fase 2: Navegación y biblioteca (4–6 sesiones)
- Inicio, Explorar, búsqueda por categorías, páginas de álbum, artista y playlist.
- Favoritos, historial y playlists locales, leyendo los archivos de siempre.
- Cola completa: aleatorio, repetir, radio/automix y continuar donde quedaste al reabrir.
- Portadas con caché pequeña en memoria, para no subir la RAM.

### Fase 3: Cuenta y letras (2–3 sesiones)
- Iniciar sesión con la cookie y reutilizar la que ya está guardada.
- Sincronizar playlists y "Me gusta" de YouTube Music.
- Letras sincronizadas con todos los proveedores, traducción y romanización.

### Fase 4: Integración con Windows (3–4 sesiones)
- Bandeja y cerrar a la bandeja, panel multimedia y teclas multimedia, botones de la barra de tareas.
- Instancia única, inicio con Windows, mini reproductor, isla dinámica, Discord y atajos de teclado.
- Los atajos de una sola letra no deben reaccionar mientras se escribe en un campo de texto.

### Fase 5: Audio y funciones de uso diario (4–5 sesiones)
- Ecualizador, normalización, velocidad, crossfade y temporizador.
- Descargas sin conexión, música de la PC con sus metadatos, SponsorBlock y reintentos cuando YouTube está ocupado.
- Last.fm y ListenBrainz, estadísticas y Echo Wrapped, bloqueos de contenido y copias de seguridad.

### Fase 6: Funciones avanzadas (6–8 sesiones)
- Echo Connect, Escuchar juntos, Spotify (biblioteca, importar, Canvas) y Echo Find (reconocer canciones).
- Music Flow y playlists con IA, comentarios y podcasts.
- Canvas y modo video con mpv.

### Fase 7: Lanzamiento (2 sesiones)
- Instalador MSI con el mismo identificador de actualización, para que las 1.3.x se actualicen solas.
- Pruebas en tu PC, beta publicada como *prerelease* y mediciones de RAM, arranque y tamaño.
- Publicar la **2.0.0** y unir la rama a `main`.

**Total aproximado: 24–32 sesiones.**

## Riesgos y cómo los manejamos

| Riesgo | Qué hacemos |
|---|---|
| YouTube cambia su API | Mantener el cliente propio, igual que hoy, más `yt-dlp` de respaldo |
| Slint no trae video | Dejar el video para la Fase 6 con mpv; si no convence, Canvas como imagen fija |
| Spotify y Echo Find son grandes de portar | Van al final; la app es útil sin ellos desde la Fase 3 |
| Que la versión Rust lea mal los datos actuales | Pruebas con copias de tus archivos reales, y la versión Rust nunca borra campos que no conoce |
| Dos versiones en paralelo durante meses | `main` solo recibe arreglos; las funciones nuevas van directo a Rust |

## Avance

### Fases 0 y 1 (2026-12-10)
- Rama `rust` con *workspace* (`app`, `ytmusic`, `audio`), GPL-3.0, README, script `scripts/cargo-msvc.cmd` y compilación en GitHub Actions.
- Ventana Slint con el tema "Echo" oscuro, barra lateral, buscador, lista de resultados con carátulas y barra del reproductor.
- YouTube Music: sesión de invitado, búsqueda de canciones y audio con el cliente VISIONOS, con `yt-dlp` de respaldo y reintentos cuando YouTube está ocupado.
- Audio: empieza a sonar en ~0,6 s mientras descarga; pausa, adelantar, volumen y paso automático a la siguiente.
- Mediciones en esta PC, reproduciendo: **~48 MB de RAM** (22 MB privados), **0,3 % de CPU**, programa de **~15 MB**.
- Decisión: se dibuja por software en vez de OpenGL, porque OpenGL subía la memoria en reposo de 37 a 92 MB.
- Pendiente para la Fase 2: la cola es la lista de resultados; aún no hay aleatorio, repetir ni radio.

### Fase 2 (2026-12-10)
- Inicio, Explorar (con estados de ánimo y géneros), páginas de categoría, álbum, artista y playlist, con botón para volver atrás.
- Biblioteca con Favoritos, Historial y Playlists, leídos de los mismos `library.json` y `playlists.json` de la versión Kotlin. Se conservan los campos que esta versión no conoce, cada guardado pasa por un archivo temporal y un archivo dañado se aparta en vez de sobrescribirse.
- Cola completa: aleatorio (la canción actual sigue primero y al apagarlo vuelve el orden original), repetir todo/una/no, radio automática al reproducir una sola canción o un resultado de búsqueda, y panel de cola.
- Al reabrir, la sesión vuelve en pausa en el mismo punto (`playback_session.json`) y al darle play sigue desde ahí (~0,9 s).
- Carátulas: solo se descargan las que están en pantalla y se guardan en un caché de 24 MB en memoria.
- Mediciones: **35–65 MB de RAM** según la página (65 MB en Inicio con todas las carátulas), **48 MB** reproduciendo.
- Pendiente: crear playlists y añadir canciones desde la app, y el menú de cada canción (Fase 3).

### Fase 3 (2026-12-10)
- Cuenta: inicio de sesión en una ventana de Edge o Chrome (la contraseña se escribe solo en la página de Google) o pegando la cookie. La cookie se guarda cifrada con DPAPI y se reutiliza al abrir.
- Sincronización de las playlists y de "Me gusta" de YouTube Music. Una playlist con canciones nunca se vacía si YouTube devuelve una lista vacía.
- Letras de YouLy+, Paxsenix, BetterLyrics, SimpMusic, LRCLIB, KuGou y YouTube Music, pedidas en paralelo. Gana la primera sincronizada por prioridad, como en Kotlin; tarda ~150 ms con la caché vacía. Hay resaltado palabra por palabra, segunda voz y coros, y se puede elegir otro proveedor.
- Romanización de japonés (diccionario IPADIC completo dentro del programa, con lindera), coreano, chino (pinyin), cirílico, hindi y punyabí. Traducción con tu propia clave de OpenRouter, DeepL o Mistral, guardada cifrada. Se configura en Ajustes → Letras.
- Menú "⋯" en cada canción con estas opciones: reproducir a continuación, añadir a la cola, iniciar radio, añadir a una playlist (o crear una nueva), favoritos, ir al álbum o al artista, y quitar de la cola o de la playlist local.
- Mediciones: **~57 MB de RAM** reproduciendo con la letra abierta. El programa pasó de ~20 MB a **~69 MB** por el diccionario japonés (elegido así a propósito).
- Conocido: Paxsenix responde 403 (Cloudflare) y se salta; los demás proveedores lo cubren.
- No probado aún con clics reales: el inicio de sesión (lo hace el usuario), la traducción con una clave real y añadir a una playlist de YouTube Music.

### Fase 4 (2026-12-14)
- Bandeja del sistema con menú (reproducir, siguiente, anterior, mini reproductor, mostrar u ocultar, salir). Al cerrar la ventana sigue sonando ahí, si "Cerrar a la bandeja" está activado.
- Una sola copia a la vez: abrirla otra vez muestra la que ya estaba abierta (mismo puerto y protocolo que la versión Kotlin). "Iniciar con Windows" usa el mismo valor del registro que Kotlin y solo se activa en la versión instalada.
- Panel multimedia de Windows con título, artista, carátula y progreso. Desde ahí funcionan pausa, siguiente y adelantar, y también las teclas multimedia, aun con la ventana oculta.
- Botones ⏮ ⏯ ⏭ en la vista previa de la barra de tareas.
- Atajos de teclado: espacio, flechas, M, N, P, L, S, R, Ctrl+F/M/W/Q y Esc. Solo usan teclas que nadie más tomó, así que escribir en un campo no los activa (probado).
- Mini reproductor e isla dinámica (cerrada, una píldora arriba con la canción; abierta al pasar el mouse, con carátula, progreso y controles). Aparecen sin quitar el foco al juego o programa que tengas al frente, y la isla se oculta sola con un programa en pantalla completa.
- Estado "Escuchando" en Discord, con el mismo id de app que Kotlin (se puede apagar).
- Sección "Ventana y sistema" en Ajustes con todas estas opciones.
- Mediciones: **60–66 MB de RAM** reproduciendo con la isla, **~77 MB** con isla y mini reproductor abiertos; 0,1 % de CPU.
- Pendiente de probar con clics reales: la bandeja, los botones de la barra de tareas, pasar el mouse sobre la isla, arrastrar el mini reproductor y Discord (en las pruebas se apagó para no publicar nada en tu perfil).

## Qué necesitaba aprobación (aprobado)

1. Crear la rama `rust` en GitHub y empezar por las Fases 0 y 1.
2. Que la versión Rust lea y escriba los mismos archivos de `~/.echomusic`. Mientras la pruebes, conviene hacer una copia de seguridad desde Ajustes.
