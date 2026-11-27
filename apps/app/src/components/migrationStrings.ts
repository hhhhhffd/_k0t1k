export const migrationStrings = {
  ru: {
    title: 'Перенести на…', target: 'Выберите целевую версию', review: 'Проверить моды', back: 'Назад',
    sourceUnchanged: 'Исходный экземпляр останется без изменений',
    description: 'Будет создан отдельный экземпляр. Оригинал не изменится. Локальные миры и другие файлы копируются, кроме mods, coremods и config. Общие папки и их содержимое не копируются и не подключаются; ссылки и точки повторной обработки пропускаются.',
    checking: 'Поиск совместимых версий…', preflighting: 'Проверка обязательных зависимостей…', retry: 'Повторить проверку', found: 'Найдена версия', not_found: 'Совместимая версия не найдена', check_failed: 'Ошибка проверки', disabled: 'Плагин Migrator выключен',
    plugin: 'Включить плагин в настройках', pending: 'Повторите проверку, явно пропустите моды с ошибкой или включите Migrator.', skipFailed: 'Пропустить этот мод', startAgain: 'Начать новый перенос', conflict: 'Конфликт обязательных версий зависимостей; снимите выбор конфликтующих модов', preflightFailed: 'Не удалось проверить совместимость выбранных версий',
    noMods: 'В исходном экземпляре нет включённых модов.', create: 'Создать копию и установить выбранные', creating: 'Создание и установка…',
    installError: 'Не удалось установить', blocked: 'Заблокированные файлы', unresolved: 'Неразрешённые зависимости', done: 'Копия создана', open: 'Открыть копию', workshop: 'Перенести с нейросетью',
    nextMissing: 'Совместимые версии не найдены. Поочерёдно перенесите эти моды с нейросетью и установите результат в созданную копию.', onlyMissing: 'Сначала создайте копию с найденными модами, затем перенесите недостающие с нейросетью.', choose: 'Выберите другую версию Minecraft или загрузчика.',
  },
  en: {
    title: 'Migrate to…', target: 'Choose the target version', review: 'Check mods', back: 'Back',
    sourceUnchanged: 'The original instance will remain unchanged',
    description: 'A separate instance will be created; the original stays unchanged. Local worlds and other files are copied except mods, coremods and config. Shared folders and their contents are not copied or linked; links and reparse points are skipped.',
    checking: 'Looking for compatible versions…', preflighting: 'Checking required dependencies…', retry: 'Retry check', found: 'Version found', not_found: 'No compatible version found', check_failed: 'Check failed', disabled: 'Migrator plugin is disabled',
    plugin: 'Enable plugin in settings', pending: 'Retry checks, explicitly skip failed mods, or enable Migrator.', skipFailed: 'Skip this mod without AI', startAgain: 'Start a new migration', conflict: 'Conflicting required dependency versions; deselect conflicting mods', preflightFailed: 'Could not check the selected versions',
    noMods: 'There are no enabled mods in the source instance.', create: 'Create copy and install selected', creating: 'Creating and installing…',
    installError: 'Could not install', blocked: 'Blocked files', unresolved: 'Unresolved dependencies', done: 'Copy created', open: 'Open copy', workshop: 'Migrate with AI',
    nextMissing: 'No compatible versions were found. Migrate these mods with AI one at a time and install each result in the new copy.', onlyMissing: 'First create the copy with the mods found, then migrate the missing mods with AI.', choose: 'Choose a different Minecraft or loader version.',
  },
} as const
