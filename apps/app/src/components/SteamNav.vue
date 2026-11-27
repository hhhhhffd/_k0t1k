<script setup lang="ts">
import { ArrowLeft, ArrowRight, BrainCircuit, Library, Images, Settings, UserRound } from '@lucide/vue'
import { computed } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { t } from '../i18n'
import { useSettingsStore } from '../stores/settings'

/** The Steam-like mode's top bar: history arrows and big section links instead of the toolbar. */
const settings = useSettingsStore()
const route = useRoute()
const router = useRouter()

const account = computed(() => settings.settings?.accounts.find((a) => a.id === settings.settings?.selectedAccountId))
const links = computed(() => [
  { icon: Library, label: t.nav.library, active: route.name === 'library' || route.name === 'instance', go: () => router.push('/') },
  { icon: Images, label: t.gallery.title, active: route.name === 'gallery', go: () => router.push('/gallery') },
  { icon: BrainCircuit, label: t.settings.sections.ai, active: route.name === 'ai', go: () => router.push('/ai') },
  { icon: Settings, label: t.nav.settings, active: route.name === 'settings', go: () => router.push('/settings') },
  { icon: UserRound, label: account.value?.name ?? t.account.none, active: route.name === 'accounts', go: () => router.push('/accounts') },
])
</script>

<template>
  <div class="flex h-12 shrink-0 items-center gap-1 border-b border-line bg-surface px-3">
    <button class="btn btn-ghost btn-icon h-8 w-8" :title="t.nav.back" :aria-label="t.nav.back" @click="router.back()"><ArrowLeft :size="18" class="text-icon" /></button>
    <button class="btn btn-ghost btn-icon mr-1 h-8 w-8 sm:mr-3" :title="t.nav.forward" :aria-label="t.nav.forward" @click="router.forward()"><ArrowRight :size="18" class="text-icon" /></button>
    <button
      v-for="link in links"
      :key="link.label"
      class="nav-link h-full min-w-0 flex-1 justify-center px-2 text-[18px] font-bold tracking-wide uppercase transition-colors sm:flex-none sm:px-3"
      :class="link.active ? 'nav-link-active text-accent' : 'text-fg hover:text-accent'"
      :title="link.label"
      :aria-label="link.label"
      :aria-current="link.active ? 'page' : undefined"
      @click="link.go()"
    >
      <component :is="link.icon" :size="19" class="sm:hidden" />
      <span class="hidden max-w-60 truncate sm:block">{{ link.label }}</span>
    </button>
  </div>
</template>

<style scoped>
.nav-link {
  display: flex;
  align-items: center;
  border-bottom: 3px solid transparent;
  padding-top: 3px;
}
.nav-link-active {
  border-bottom-color: var(--c-accent);
}
</style>
