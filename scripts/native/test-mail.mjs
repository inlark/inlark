// Invoked by ../stalwart-test.mjs --native after provisioning the test mailbox.
import { spawnSync } from 'node:child_process'

const ca = process.env.STALWART_TEST_CA
if (!ca) throw new Error('Run node scripts/stalwart-test.mjs --native')

function cargoTest(args, env = process.env) {
  const result = spawnSync(
    'cargo',
    ['test', '--locked', '-p', 'inlark-core', '--test', 'stalwart', ...args],
    {
      stdio: 'inherit',
      env,
    },
  )
  if (result.error) throw result.error
  if (result.status !== 0) process.exit(result.status ?? 1)
}

// Resolve and build dependencies with normal trust before switching to the disposable test CA.
cargoTest(['--no-run'])
cargoTest(['--offline', '--', '--ignored', '--test-threads=1'], {
  ...process.env,
  SSL_CERT_FILE: ca,
})
