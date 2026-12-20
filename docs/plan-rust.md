# Plan de trabajo: Echo Music para PC en Rust + Slint

Estado: **aprobado el 2026-12-10**. Fases 0 a 3 terminadas el 2026-12-10, la 4 el 2026-12-14, la 5 el 2026-12-17 y la 6 el 2026-12-18; la 7 en curso (ver "Avance").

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
| video | Canvas y modo video | Media Foundation de Windows (sin librerías extra) |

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
- Canvas y modo video (con el decodificador de Windows en lugar de mpv).

### Fase 7: Lanzamiento (2 sesiones)
- Instalador MSI con el mismo identificador de actualización, para que las 1.3.x se actualicen solas.
- Pruebas en tu PC, beta publicada como *prerelease* y mediciones de RAM, arranque y tamaño.
- Publicar la **2.0.0** y unir la rama a `main`.

**Total aproximado: 24–32 sesiones.**

## Riesgos y cómo los manejamos

| Riesgo | Qué hacemos |
|---|---|
| YouTube cambia su API | Mantener el cliente propio, igual que hoy, más `yt-dlp` de respaldo |
| Slint no trae video | Resuelto en la Fase 6: Windows decodifica y Slint dibuja cada cuadro |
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
  - Desde 2.0.0-beta.2 la isla tiene lo mismo que la de la versión anterior: anillo de progreso, reloj y barras al ritmo cerrada; una píldora con la letra en vivo; abierta, tres páginas (reproductor, a continuación y controles con volumen, aleatorio, repetir, me gusta y temporizador) y la vista con letra teñida con el color de la carátula. Cambia de tamaño con una animación suave y la forma de muesca pegada al borde.
- Estado "Escuchando" en Discord, con el mismo id de app que Kotlin (se puede apagar).
- Sección "Ventana y sistema" en Ajustes con todas estas opciones.
- Mediciones: **60–66 MB de RAM** reproduciendo con la isla, **~77 MB** con isla y mini reproductor abiertos; 0,1 % de CPU.
- Pendiente de probar con clics reales: la bandeja, los botones de la barra de tareas, pasar el mouse sobre la isla, arrastrar el mini reproductor y Discord (en las pruebas se apagó para no publicar nada en tu perfil).

### Fase 5 (2026-12-17)
- Sonido: ecualizador de 10 bandas con los mismos ajustes que Kotlin (y el mismo `equalizer.json`), velocidad de 0,5× a 2× sin cambiar el tono de la voz, transición suave entre canciones (0–15 s), normalización del volumen con el nivel que YouTube da a cada canción y los niveles Bajo/Normal/Alto/Muy alto (misma fórmula que Kotlin). Todo pasa por una etapa de efectos propia entre el decodificador y la salida.
- Temporizador para pausar en 5–90 minutos o al terminar la canción, en la barra del reproductor.
- SponsorBlock (apagado al inicio, como en Kotlin): salta intros, finales, patrocinios y partes sin música.
- Descargas: "Descargar" en el menú de cada canción. Se guardan como `<id>.m4a` en la misma carpeta y con el mismo `downloads.json` que Kotlin, y se reproducen desde el disco sin internet. Pestaña "Descargas" en Biblioteca.
- Música de la PC: pestaña "En tu PC" para elegir carpetas. Lee MP3, M4A, FLAC, OGG, WAV, AIFF y ALAC con sus etiquetas y carátulas, con el mismo `local_library.json` e ids que Kotlin, y busca otra vez al abrir. Los archivos nombrados con el código de un video (playlists bajadas de YouTube Music) toman título, artista y portada de YouTube, una sola vez.
- Last.fm (con tu propia API key, autorizando en el navegador) y ListenBrainz (con tu token): "escuchando ahora" y la escucha al oír la mitad o 4 minutos, con las mismas reglas que Kotlin. Claves cifradas igual que en Kotlin.
- Echo Wrapped: minutos, reproducciones, artistas y canciones más escuchadas, y racha de días, con el mismo `stats.json`.
- Contenido: ocultar canciones explícitas y videos musicales, "No me gusta" y bloquear artistas desde el menú de cada canción (mismo `blocked.json`), con la lista para deshacerlo en Ajustes.
- Copias de seguridad en .zip con el mismo formato que Kotlin: no incluyen la cuenta de YouTube, las descargas ni las claves, y al restaurar se conservan las claves de esta PC.
- Los reintentos cuando YouTube está ocupado ya venían de la Fase 1.

### Fase 6 (2026-12-17 y 2026-12-18)
- Echo Connect con Echo Music para Android, con el mismo protocolo que Kotlin. Usa el puerto 45871, mDNS `_echomusic._tcp`, un código de 6 dígitos que dura 60 s y el mismo `echo_connect.json`.
  - Viene apagado. Se activa en Ajustes.
  - Busca celulares en la misma Wi-Fi y se empareja en los dos sentidos: la PC muestra el código o escribes el del celular.
  - "Enviar al celular" y "Traer aquí" siguen en el mismo segundo.
  - Una barra muestra lo que suena en el celular, con sus controles.
  - Sincroniza las playlists locales sumando canciones, sin quitar ninguna.
  - Compartir la cuenta es opcional y viene apagado.
  - Solo el celular emparejado puede controlar la PC.
  - Si estás en un juego en pantalla completa, una petición de emparejar solo hace parpadear el botón de la barra de tareas.
  - Probado con un celular simulado: emparejar con código incorrecto y correcto, controlar, recibir y enviar música, sincronizar y desemparejar. También encontró un celular real en la red.
- Comentarios de YouTube de la canción que suena, en un panel al lado (botón junto a la letra). Muestran foto, fecha y "me gusta", y tienen "Ver respuestas" y "Cargar más". Las canciones de la PC no tienen comentarios. Probado con una canción real.
- Podcasts:
  - Las páginas de un podcast muestran sus episodios más nuevos, hasta 5 páginas, con su duración.
  - Los episodios se reproducen como canciones, y su nombre de autor abre el podcast.
  - En Inicio, las tarjetas de episodios se reproducen.
  - Probado con un podcast real de 334 episodios.
- Music Flow (nuevo en el menú):
  - Muestra una canción a la vez, en grande, y la que se ve es la que suena.
  - Se pasa a la siguiente con la rueda, las flechas o los botones.
  - Sale de radios de lo que suena, tu historial y tus favoritos, con las mismas reglas que Kotlin: no repite canciones ni pone al mismo artista seguido, y sube a los artistas que te gustan.
  - Tiene "Me gusta", "No me interesa", "Menos como esto" y "Radio".
  - Sin internet usa tus descargas.
  - Probado: armó 50 canciones y pasó de una a otra.
- Playlists con IA con tu propia clave, la de la traducción de letras (OpenRouter o Mistral). Usan los mismos pedidos a la IA que Kotlin:
  - "Crear con IA" a partir de una idea.
  - "De tus gustos" a partir de tus canciones más escuchadas y tus favoritos.
  - "Modificar con IA" en las playlists de esta PC.
  - Probado sin clave: pide la clave. La creación real queda por probar con tu clave.
- Spotify (Biblioteca → Spotify):
  - Importar una playlist pública con su enlace, sin cuenta (también los enlaces `intl-es`). Probado: "Today's Top Hits", 50 de 50 canciones encontradas en YouTube Music.
  - Iniciar sesión con Spotify en tu navegador: se guarda solo la cookie `sp_dc`, cifrada con Windows, y nunca en las copias de seguridad.
  - Con la sesión iniciada se ven tus playlists (también las de carpetas) y "Tus me gusta". Al abrir una, sus canciones se buscan en YouTube Music y quedan como playlist de esta PC. Con el botón de actualizar se vuelven a traer.
  - Cada canción se elige por título, artistas y duración, como en Kotlin, y se buscan 6 a la vez.
  - Falta probar con una cuenta real. Los Canvas de Spotify quedan para el modo video con mpv.
- Echo Find (en el menú):
  - Escucha 10 segundos del micrófono predeterminado y reconoce la canción con Shazam, con la misma huella de audio que la app Kotlin.
  - Si no se oye nada, lo dice. Si encuentra la canción, se puede reproducir o buscar.
  - Guarda el historial en `recognition_history.json` (salvo con "Pausar historial"), y cada canción se puede reproducir o quitar.
  - Probado con el audio de una canción bajada de YouTube: reconoció "Despacito". El botón del micrófono no se probó, para no grabarte.
- Escuchar juntos (en el menú):
  - Usa los mismos servidores y el mismo formato (protobuf) que la app Kotlin y la de celular, así que se puede compartir sala con ellas.
  - Se puede crear una sala o unirse con un código. El anfitrión aprueba a quien entra, o lo hace solo con "Aprobar solicitudes automáticamente".
  - La canción, la pausa, la reproducción y los saltos del anfitrión llegan a los oyentes. Ellos se corrigen solo si se desfasan más de 1,5 a 2,5 segundos, como en Kotlin.
  - Tiene la lista de participantes, el chat, "Resincronizar" y reconexión si se corta (hasta 5 intentos).
  - Probado contra el servidor real con dos clientes de prueba.
- Reproductor grande (clic en la portada de la barra de abajo):
  - Muestra la portada en grande, con el botón de video y "Me gusta".
  - Los videos los decodifica Windows (Media Foundation), así que no hace falta mpv ni otra descarga de 100 MB.
  - Modo video: busca el video oficial con las mismas reglas que Kotlin, lo baja en 480p y lo sigue al segundo de la canción, también al saltar o pausar. Los videos de YouTube vienen en DASH y se convierten a MP4 normal (sin volver a codificar) para poder saltar. Se guardan los últimos 6.
  - Canvas: la portada animada de Spotify (con tu cuenta) o de Apple Music, en bucle sobre la portada. Se puede apagar en Ajustes → "Portada animada (Canvas)". Se guardan unos 150 MB en `canvas_cache`.
  - Solo se decodifica mientras el reproductor grande está abierto. Tidal todavía no está como fuente de Canvas.

### Fase 7 (en curso, 2026-12-18)
- Actualizaciones automáticas (`crates/updater`), iguales a las de la 1.3.6: busca en GitHub a los 20 s de abrir y cada 3 horas, baja el `.msi`, comprueba su SHA-256 y lo instala sin preguntar al cerrar, o sola tras 5 minutos oculta en la bandeja sin música. Usa la misma carpeta y archivos (`%LOCALAPPDATA%\EchoMusic-updates`), así que cuando la 1.3.x se actualice a la 2.0, la 2.0 avisa "Echo Music se actualizó". Una beta también recibe betas nuevas; una versión normal, solo versiones normales. En Ajustes → Acerca de: versión, "Buscar ahora", "Reiniciar y actualizar" y los interruptores.
- Instalador MSI (`packaging/EchoMusic.wxs`, `scripts/build-msi.ps1`, WiX 3.11): mismo código de actualización, carpeta (`%LOCALAPPDATA%\EchoMusic`) y nombre de programa (`EchoMusic.exe`) que la 1.3.x, por usuario y sin pedir permisos de administrador. Accesos en el escritorio y en el menú Inicio; el `.exe` lleva el ícono.
- Probado en esta PC:
  - Instalar la 1.3.6 y encima la 2.0.0-beta.1 con los mismos parámetros que usa el actualizador de la 1.3.6 (`msiexec /i … /qn`): código 0, queda un solo producto instalado y se borran los 283 archivos de la versión Kotlin.
  - Actualización sola: la copia instalada, oculta en la bandeja y con una lista de prueba que ofrecía otra versión, la encontró y la verificó, y a los 5 minutos se cerró, la instaló (código 0) y se abrió otra vez en la bandeja.
  - Desinstalar no deja programa, accesos ni registro, y no toca `~/.echomusic`.
- Mediciones: instalador de **17,8 MB** (la 1.3.6 instalada ocupa ~160 MB); el programa ocupa 77 MB por el diccionario japonés. Abre en **70–160 ms** y usa **~45 MB** de RAM oculta en la bandeja (12 MB privados).
- **Beta publicada** el 2026-12-18 como *prerelease*: [v2.0.0-beta.1](https://github.com/DODGESITO/echo-music-desktop/releases/tag/v2.0.0-beta.1). GitHub sigue dando la 1.3.6 como última versión, así que las 1.3.x no la reciben; el actualizador Rust probado contra GitHub: una beta anterior la encuentra, la beta está al día y una versión normal no ve las betas.
- **Beta 2** publicada el 2026-12-19 como *prerelease* (v2.0.0-beta.2): isla dinámica igual a la de la 1.3.6 y animada, animaciones de páginas y paneles, y la isla ya no se cierra al cambiar de página. Además del MSI se sube el `.exe` suelto; el actualizador solo mira el `.msi`.
- **Mismo diseño que la 1.3.6** (2026-12-19): la barra lateral (MENÚ / DESCUBRE, Echo Wrapped, tarjeta de cuenta y modo solo íconos bajo 1100 px), la barra del reproductor, el reproductor grande (cola, letras y comentarios como pestañas a la derecha, con "Agregar a playlist", "Descargar", "Radio" y "Más"), Inicio (saludo, Music Flow / De tus gustos / Crear con IA y "Escuchado recientemente"), Explorar con el buscador y las pestañas Descubrir / Resultados (ya no hay barra de búsqueda arriba), Biblioteca (pestañas con número, menú "Nueva" y playlists en cuadrícula) y Ajustes (pestañas y tarjetas con ícono, interruptores y deslizadores con el color de la app). Probado a 1296×839 y al tamaño mínimo (900×600). Después también: álbum, artista y playlist como ventanas flotantes, las pestañas Álbumes, Artistas y Apariencia (color de acento y fondo), y las ventanas de ecualizador, Echo Find, Wrapped, IA, agregar a playlist, Escuchar juntos, importar de Spotify e iniciar sesión en YouTube con el mismo diseño.
- **Beta 3** (2.0.0-beta.3, compilada el 2026-12-19, sin publicar): todo el diseño de la 1.3.6.
- Falta: que la pruebes en tu PC, y después publicar la 2.0.0 (esa sí llega sola a las 1.3.5+) y unir la rama a `main`.

## Qué necesitaba aprobación (aprobado)

1. Crear la rama `rust` en GitHub y empezar por las Fases 0 y 1.
2. Que la versión Rust lea y escriba los mismos archivos de `~/.echomusic`. Mientras la pruebes, conviene hacer una copia de seguridad desde Ajustes.
