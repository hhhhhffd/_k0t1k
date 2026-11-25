<script setup lang="ts">
import { Check, FileDown, FileUp, Trash2, UserPlus } from '@lucide/vue'
import { ref } from 'vue'
import AccountLoginDialog from '../components/AccountLoginDialog.vue'
import AccountTransferDialog from '../components/AccountTransferDialog.vue'
import ConfirmDialog from '../components/ConfirmDialog.vue'
import type { Account } from '../api/types'
import { t } from '../i18n'
import { useSettingsStore } from '../stores/settings'
import { useTasksStore } from '../stores/tasks'

/** The accounts page: the signed-in accounts, which one plays, and the ways to add one. */
const store = useSettingsStore()
const tasks = useTasksStore()

const newName = ref('')
const nameInput = ref<HTMLInputElement | null>(null)
const invalidName = ref(false)
const adding = ref(false)
const removing = ref<Account | null>(null)
const loginKind = ref<'microsoft' | 'elyby' | null>(null)
/** The account being exported, or `'import'` while the import dialog is open. */
const transfer = ref<Account | 'import' | null>(null)

async function addAccount() {
  const name = newName.value.trim()
  if (adding.value || !name) return
  if (!/^[a-zA-Z0-9_]{3,16}$/.test(name)) {
    invalidName.value = true
    nameInput.value?.focus()
    return
  }
  invalidName.value = false
  adding.value = true
  const added = await tasks.guard(() => store.addAccount(name))
  adding.value = false
  if (added && newName.value.trim() === name) newName.value = ''
}

function confirmRemove() {
  const account = removing.value
  removing.value = null
  if (account) void tasks.guard(() => store.removeAccount(account.id))
}
</script>

<template>
  <div v-if="store.settings" class="mx-auto flex w-full max-w-3xl flex-col gap-4 p-6">
    <h1 class="text-xl font-bold">{{ t.account.title }}</h1>
    <section class="card p-4">
      <ul class="flex flex-col gap-1.5">
        <li v-for="acc in store.settings.accounts" :key="acc.id" class="flex items-center gap-3 rounded-lg bg-raised px-3 py-2">
          <span class="min-w-0 flex-1 truncate font-medium">{{ acc.name }}</span>
          <span class="badge">{{ t.account.kinds[acc.kind] }}</span>
          <span v-if="store.settings.selectedAccountId === acc.id" class="badge badge-accent"><Check :size="12" />{{ t.settings.selected }}</span>
          <button v-else class="btn h-7" @click="tasks.guard(() => store.selectAccount(acc.id))">{{ t.settings.select }}</button>
          <button v-if="acc.kind !== 'offline'" class="btn btn-ghost btn-icon h-7 text-muted" :aria-label="t.account.exportAction" :title="t.account.exportAction" @click="transfer = acc"><FileDown :size="15" /></button>
          <button class="btn btn-ghost btn-icon h-7 text-muted hover:!text-danger" :aria-label="t.common.delete" @click="removing = acc"><Trash2 :size="15" /></button>
        </li>
      </ul>
      <div class="mt-3 flex flex-wrap gap-2">
        <button class="btn" @click="loginKind = 'microsoft'"><UserPlus :size="15" />{{ t.account.signInMicrosoft }}</button>
        <button class="btn" @click="loginKind = 'elyby'"><UserPlus :size="15" />{{ t.account.signInElyby }}</button>
        <button class="btn" @click="transfer = 'import'"><FileUp :size="15" />{{ t.account.importAction }}</button>
      </div>
      <form class="mt-3" @submit.prevent="addAccount">
        <div class="flex gap-2">
          <input ref="nameInput" v-model="newName" class="input" :placeholder="t.settings.nickname" maxlength="16" :aria-label="t.settings.nickname" :aria-invalid="invalidName" :aria-describedby="invalidName ? 'offline-name-error' : undefined" @input="invalidName = false" />
          <button class="btn btn-primary" type="submit" :disabled="adding || !newName.trim()"><UserPlus :size="15" />{{ t.settings.addAccount }}</button>
        </div>
        <p v-if="invalidName" id="offline-name-error" class="mt-1 text-danger" role="alert">{{ t.account.invalidOfflineName }}</p>
      </form>
    </section>
    <ConfirmDialog v-if="removing" :title="t.account.removeTitle(removing.name)" :text="removing.kind === 'offline' ? t.account.removeOfflineNotice : t.account.removeOnlineNotice" :confirm-label="t.account.removeAccount" :cancel-label="t.account.keepAccount" @confirm="confirmRemove" @close="removing = null" />
    <AccountLoginDialog v-if="loginKind" :kind="loginKind" @close="loginKind = null" />
    <AccountTransferDialog v-if="transfer" :account="transfer === 'import' ? undefined : transfer" @close="transfer = null" />
  </div>
</template>
