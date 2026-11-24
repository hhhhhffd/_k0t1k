# Вызов нативного редактора из оверлея (Windows)

Путь редактора — тот же `_k0t1k.exe`. Режим редактора разбирается до запуска Tauri и не использует WebView, локальный HTTP-сервер или запущенное окно лаунчера.

```text
_k0t1k.exe --edit-screenshot <instance-id> <file-name> [--portable-here]
_k0t1k.exe --edit-shared-screenshot <file-name> [--portable-here]
```

Доступны только PNG/JPEG из папки `screenshots` указанной сборки или из общей папки скриншотов. Передаётся имя файла, **не абсолютный путь**. Для общего скриншота, сделанного играющей сборкой с подключённой общей папкой, используйте её обычный `instance-id`: лаунчер сам разрешит ссылку. Сохранение создаёт отдельный PNG рядом со снимком.

При запуске игры с оверлеем лаунчер передаёт три JVM-свойства:

- `k0t1k.screenshotEditor.executable` — полный путь exe;
- `k0t1k.screenshotEditor.instanceId` — ID сборки;
- `k0t1k.screenshotEditor.portableHere` — нужно ли передать флаг `--portable-here`.

Из Java передавайте аргументы отдельно, без shell. Пример для уже сохранённого снимка сборки:

```java
String executable = System.getProperty("k0t1k.screenshotEditor.executable");
String instance = System.getProperty("k0t1k.screenshotEditor.instanceId");
if (executable != null && instance != null) {
    java.util.List<String> args = new java.util.ArrayList<>();
    args.add(executable);
    args.add("--edit-screenshot");
    args.add(instance);
    args.add(screenshotPath.getFileName().toString());
    if (Boolean.getBoolean("k0t1k.screenshotEditor.portableHere")) {
        args.add("--portable-here");
    }
    new ProcessBuilder(args).start();
}
```

Отдельная кнопка в JVM-оверлее должна вызывать этот контракт. В этом репозитории находится поставляемый JAR, а не исходный код интерфейса оверлея.
