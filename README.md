# SC Lite

Лёгкий веб-плеер SoundCloud: поиск, чарты по жанрам, «Моя волна», избранное, снег и настройки оформления.

Бэкенд — один файл на Python (стандартная библиотека, без зависимостей). Фронтенд — один `static/index.html`.

## Локальный запуск

```bash
python3 sc_lite.py
# открыть http://127.0.0.1:8080
```

## Загрузка на GitHub и хостинг

GitHub Pages **не подходит**: сайту нужен Python-бэкенд `/api/*` (SoundCloud не разрешает браузеру напрямую запрашивать свой API из-за CORS). Загрузите репозиторий на GitHub и подключите его к бесплатному хостингу с поддержкой Python:

### Render (проще всего)

1. Загрузите все файлы из этого репозитория на GitHub.
2. Зайдите на render.com → **New** → **Blueprint** (или **Web Service**) и выберите репозиторий.
3. Render сам прочитает `render.yaml` и запустит `python3 sc_lite.py`.
4. Через пару минут сайт будет доступен по адресу вида `https://sc-lite.onrender.com`.

Бесплатный инстанс Render может «засыпать» при простое — первый запрос после паузы грузится ~30–60 секунд.

### Railway / любой VPS

- Start command: `python3 sc_lite.py`
- Порт берётся из переменной окружения `PORT`, сервер сам слушает `0.0.0.0`.
- Для VPS: `PORT=8080 python3 sc_lite.py` (или через systemd/screen/tmux).

### Docker

```bash
docker build -t sc-lite .
docker run -p 8080:8080 sc-lite
```

## Файлы

- `sc_lite.py` — Python-сервер и прокси SoundCloud API
- `static/index.html` — весь интерфейс плеера
- `static/charts.json` — снимок чартов
- `static/icon.svg`, `static/manifest.webmanifest` — PWA-иконка и манифест
- `render.yaml`, `Procfile`, `Dockerfile`, `requirements.txt` — конфиги для хостинга
