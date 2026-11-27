import { language } from '../i18n'

export function migrationStrings() {
  return language.value === 'ru' ? {
    heading: 'Поиск совместимых версий', checking: 'Поиск…', found: 'Найдена совместимая версия', missing: 'Совместимая версия не найдена',
    failed: 'Не удалось выполнить поиск', disabled: 'Поиск отключён или плагин не установлен', retry: 'Повторить поиск',
    enable: 'Включите плагин modpacks-migrator и повторите поиск.', install: 'Установить найденную версию', installed: 'Установлена совместимая версия',
    partial: 'Установка завершена не полностью: проверьте заблокированные файлы и зависимости.',
    noInstall: 'Совместимая версия не установлена. Проверьте заблокированные файлы и зависимости.',
    workshop: 'Перенести с помощью ИИ', targetChanged: 'Версия Minecraft или загрузчик изменились. Закройте окно и повторите добавление.',
  } : {
    heading: 'Find compatible versions', checking: 'Searching…', found: 'Compatible version found', missing: 'No compatible version found',
    failed: 'Search failed', disabled: 'Search is disabled or the plugin is not installed', retry: 'Retry search',
    enable: 'Enable the modpacks-migrator plugin and retry.', install: 'Install compatible version', installed: 'Compatible version installed',
    partial: 'Installation is incomplete: check blocked files and dependencies.',
    noInstall: 'The compatible version was not installed. Check blocked files and dependencies.',
    workshop: 'Migrate with AI', targetChanged: 'The Minecraft version or loader has changed. Close this dialog and add the file again.',
  }
}
