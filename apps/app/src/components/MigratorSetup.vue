<script setup lang="ts">
import { computed, ref } from 'vue'
import { language } from '../i18n'
import { usePluginsStore } from '../stores/plugins'
import { errorMessage } from '../utils/format'

withDefaults(defineProps<{ disabled?: boolean }>(), { disabled: false })
const emit = defineEmits<{ busy: [value: boolean]; ready: [] }>()
const plugins = usePluginsStore()
const busy = ref(false)
const error = ref('')
const text = computed(() => language.value === 'ru' ? {
  description: 'Для поиска установите или включите официальный плагин modpacks-migrator. После этого проверка повторится.',
  action: 'Установить или включить', working: 'Подготовка плагина…',
} : {
  description: 'Install or enable the official modpacks-migrator plugin to search. The check will then run again.',
  action: 'Install or enable', working: 'Preparing plugin…',
})

async function setup() {
  if (busy.value) return
  busy.value = true; emit('busy', true); error.value = ''
  let ready = false
  try {
    await plugins.reload()
    const plugin = await plugins.infoOf('modpacks-migrator')
    if (plugin.source !== 'installed') await plugins.installMigrator()
    else if (!plugin.enabled) await plugins.setMigratorEnabled(true)
    ready = true
  } catch (e) { error.value = errorMessage(e) }
  finally { busy.value = false; emit('busy', false) }
  if (ready) emit('ready')
}
</script>

<template>
  <div class="rounded-lg border border-line bg-raised p-3">
    <p class="text-muted">{{ text.description }}</p>
    <p v-if="error" role="alert" class="mt-2 break-words text-danger">{{ error }}</p>
    <button class="btn mt-2" :disabled="busy || disabled" @click="setup">{{ busy ? text.working : text.action }}</button>
  </div>
</template>
