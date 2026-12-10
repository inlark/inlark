// First-party bridge for the synchronous safeStorage format used by inlark.
// Its only input/output channels are anonymous pipes to the native importer.
const { app, safeStorage } = require('electron')
app.setName('Inlark')
app.setPath('sessionData', app.getPath('userData'))
if (process.platform === 'linux') {
  const desktop = [process.env.XDG_CURRENT_DESKTOP, process.env.DESKTOP_SESSION].join(':')
  if (!/kde|plasma/i.test(desktop) && !process.env.KDE_FULL_SESSION)
    app.commandLine.appendSwitch('password-store', 'gnome-libsecret')
}

async function migrate() {
  await app.whenReady()
  if (!safeStorage.isEncryptionAvailable()) return app.exit(1)
  if (
    process.platform === 'linux' &&
    !['gnome_libsecret', 'kwallet', 'kwallet5', 'kwallet6'].includes(
      safeStorage.getSelectedStorageBackend(),
    )
  )
    return app.exit(1)

  const chunks = []
  let size = 0
  for await (const chunk of process.stdin) {
    size += chunk.length
    if (size > 192 * 1024) return app.exit(1)
    chunks.push(chunk)
  }
  const input = JSON.parse(Buffer.concat(chunks).toString('utf8'))
  const result = Object.create(null)
  for (const [field, encoded] of Object.entries(input)) {
    if (
      !['password', 'outgoingPassword', 'refreshToken', 'vaultKey'].includes(field) ||
      typeof encoded !== 'string' ||
      encoded.length > 64 * 1024
    )
      return app.exit(1)
    const ciphertext = Buffer.from(encoded, 'base64')
    if (!ciphertext.length || ciphertext.toString('base64') !== encoded) return app.exit(1)
    result[field] = safeStorage.decryptString(ciphertext)
  }
  process.stdout.write(JSON.stringify(result), () => app.exit(0))
}
migrate().catch(() => app.exit(1))
