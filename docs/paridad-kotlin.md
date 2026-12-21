# Paridad con la versión Kotlin 1.3.6

Lista de lo que la versión Java (Kotlin 1.3.6) tiene y la de Rust todavía no, revisada archivo por archivo
(`src/main/kotlin/echo/music/desktop/ui/**` en `main`). Se marca cada punto al terminarlo.

## Ajustes (SettingsScreen.kt, PlaybackContentSettings.kt)

Mismas tarjetas, títulos, textos y orden que en Kotlin, en cada pestaña:

- [x] **Cuentas:** CUENTA DE YOUTUBE MUSIC ("Sesión activa", "Sincronizar Playlists y Me Gusta", "Conectar Cuenta con Cookie"), SPOTIFY (estado y "Ver biblioteca"), ECHO CONNECT, REGISTRO DE ESCUCHAS (SCROBBLING), ESCUCHAR JUNTOS (estado, "Abrir Panel", "Aprobación Automática de Invitados").
- [x] **Reproducción:** AUDIO, ECUALIZADOR Y TRANSICIONES (ecualizador con "Ajustar Curva", crossfade, "Radio Infinita (Automix)", "Resplandor Ambiental", "Temporizador de Apagado" con 15/30/45/60 y "Fin de pista"), REPRODUCCIÓN ("Saltar canción si falla", "Normalizar volumen", nivel, velocidad, SponsorBlock, "Calidad de audio" Alta/Baja), CONTENIDO (explícitas, videos, "Ocultar YouTube Shorts", "Idioma del contenido", "País del contenido"), MUSIC FLOW ("Reproducción automática", "Avance automático", "Vista previa de la letra", "Ocultar reproducidas recientemente").
- [x] **Letras e IA:** LETRAS: ROMANIZACIÓN Y TRADUCCIÓN con los textos de Kotlin.
- [x] **Privacidad:** PRIVACIDAD (pausar historial, borrar historial de escucha y de Echo Find con confirmación), BLOQUEOS, COPIA DE SEGURIDAD ("Exportar copia" / "Importar copia").
- [x] **Sistema:** MOTOR DE REPRODUCCIÓN (en "Acerca de", como en Kotlin), SESIÓN Y ALMACENAMIENTO ("Biblioteca Local", "Carpeta de Descargas" con cambiar y restablecer, "Rotar Sesión de Visitante"), INTEGRACIÓN DEL SISTEMA Y ATAJOS ("Minimizar a la Bandeja", "Teclas Multimedia Globales", audífonos: pausar al desconectar y seguir al reconectar, isla dinámica, inicio con Windows, "ATAJOS DE TECLADO RÁPIDOS" como tabla), ACTUALIZACIONES. Falta solo "Ver registro" de una instalación fallida.
- [x] **Acerca de:** ACERCA DE ECHO MUSIC DESKTOP.
- [x] Funciones nuevas detrás de esas opciones: calidad de audio, saltar si falla, Shorts, idioma/país (hl/gl), las 4 de Music Flow, audífonos, Automix, resplandor, teclas multimedia opcionales, carpeta de descargas, rotar sesión de visitante, borrar historial de Echo Find. Pendientes en su pantalla: el resplandor se dibuja con el reproductor grande y la línea de letra con Music Flow.

## Listas de canciones (SongListItem.kt, SongMoreMenu.kt)

- [x] Filas como Kotlin: tarjeta con borde, portada 48 px con ecualizador encima si suena, artista en color de acento que abre al artista, botones a la vista de radio, agregar a playlist, descargar (con progreso circular), favorito, "⋮" y duración.

## Playlist abierta (PlaylistDetailModal.kt)

- [x] Renombrar (lápiz junto al título), "Guardar en biblioteca", descargar toda la playlist (con progreso y cancelar, "Descargada completa"), "Traer los cambios de YouTube Music", "Ordenar canciones" (subir y bajar), eliminar o quitar de la biblioteca con confirmación, texto de playlist vacía.
- [ ] En la Biblioteca, tarjetas de playlist con botón de reproducir y de descargar al pasar el mouse.

## Reproductor

- [ ] Reproductor grande: "Guardar cola en una playlist" y "Resplandor de la portada" (AmbientGlow.kt).
- [ ] Letras (LyricsPanel.kt): elegir la fuente, "Buscando letras en 7 fuentes...", "palabra por palabra" / "sin sincronizar", ocultar traducción.
- [ ] Aviso de actualización (UpdateBanner.kt): "Descargar", "Más tarde", "Omitir versión", "Reiniciar ahora", "Al cerrar".

## Biblioteca y pantallas

- [ ] En este PC (LocalMusicContent.kt): carpetas con botón quitar, "Escaneando... N", buscador, "Usar mi carpeta Música", "Aleatorio".
- [ ] Descubrir (DiscoverPane.kt): "Lanzamientos nuevos", error y "Volver a Descubrir".
- [ ] Music Flow (MusicFlowScreen.kt): mismo diseño, "Restaurar la cola anterior", sin conexión, opinión ("No recomendar nunca más").
- [ ] Biblioteca de Spotify (SpotifyLibraryContent.kt): "Volver a traer de Spotify" y textos.
- [ ] Artista (ArtistModal.kt): "Bloquear artista" / "Desbloquear artista".

## Ventanas

- [ ] Escuchar juntos en sala: copiar código, anfitrión/invitado, participantes con "Hacer Anfitrión" y "Expulsar", aprobar automáticamente, aviso de control.
- [ ] Echo Connect (EchoConnectUi.kt): "Echo Connect: elegir dónde suena", controles del celular (anterior, reproducir/pausar, siguiente, "Escuchar aquí"), código que cambia y última sincronización.
- [ ] Isla dinámica: flechas de página, bajar/subir volumen, mostrar/ocultar letra.
- [ ] Textos menores: Echo Find "Quitar del historial", ecualizador "Rango: -12 dB a +12 dB", Wrapped "Pistas iniciadas", mini reproductor, inicio de sesión de YouTube.
