import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { readFile } from 'node:fs/promises';
import { resolve } from 'node:path';
import { promisify } from 'node:util';
import { Keypair, PublicKey, VersionedTransaction } from '@solana/web3.js';

const root = resolve(process.argv[2] ?? '.lossle-local/rpc-fixture');
const config = JSON.parse(await readFile(resolve(root, 'keeper.json'), 'utf8'));
const owner = Keypair.fromSecretKey(Uint8Array.from(JSON.parse(await readFile(resolve(root, 'owner-keypair.json'), 'utf8'))));
assert.equal(owner.publicKey.toBase58(), config.owner);
assert.equal(config.rpc, 'http://127.0.0.1:8899');
const program = new PublicKey('6K5U3cntSSS6Sy8un494YswRg7AzuG1J747JUuwFoHss');
const hawkeye = new PublicKey('RiSeVw3ZjNfsaXPRb4mgaqYaEEt41pNNJoDvVh7pgQj');
const testApproval = process.env.LOSSLE_APPROVAL_SMOKE === '1';
const keeper = testApproval ? Keypair.fromSecretKey(Uint8Array.from(JSON.parse(await readFile(config.keeperKeypair, 'utf8')))).publicKey : null;
const { chromium } = await import(process.env.PLAYWRIGHT_MODULE ?? 'playwright');
const browser = await chromium.launch();
const context = await browser.newContext({
  viewport: { width: 1366, height: 1000 },
  ...(process.env.LOSSLE_CAPTURE ? { recordVideo: { dir: root, size: { width: 1366, height: 1000 } } } : {}),
});
const page = await context.newPage();
const errors = [];
page.on('pageerror', (error) => errors.push(error.message));
await page.exposeFunction('signFixtureMandate', (bytes) => {
  const tx = VersionedTransaction.deserialize(Uint8Array.from(bytes));
  const action = tx.message.compiledInstructions.at(-1);
  assert.ok(tx.message.staticAccountKeys[action.programIdIndex].equals(program));
  assert.ok(action.data[0] === 3 && keeper ? tx.message.staticAccountKeys[0].equals(keeper) : [0, 2].includes(action.data[0]) && tx.message.staticAccountKeys[0].equals(owner.publicKey));
  tx.sign([owner]);
  return Array.from(tx.serialize());
});
await page.addInitScript(({ address }) => {
  window.solana = {
    async connect() { return { publicKey: address }; },
    async signTransaction(tx) {
      return tx.constructor.deserialize(Uint8Array.from(await window.signFixtureMandate(Array.from(tx.serialize()))));
    },
  };
}, { address: owner.publicKey.toBase58() });

const video = page.video();
try {
  await page.goto('http://127.0.0.1:5179/');
  await page.getByRole('button', { name: 'Inspect local account' }).click();
  await page.locator('#status').getByText('No mandate', { exact: true }).waitFor();
  for (const [name, value] of Object.entries({ floorTicks: config.fixtureFloorTicks, minGain: config.fixtureMinGainQuoteLots, minLots: 3000, shallowLots: 3000, totalLots: 6000, shallowLoss: 10_000_000, totalLoss: 20_000_000 })) {
    await page.locator(`input[name="${name}"]`).fill(String(value));
  }
  await page.getByRole('button', { name: 'Review exact mandate' }).click();
  await page.getByRole('heading', { name: 'Review before signing' }).waitFor();
  if (video) await page.waitForTimeout(1800);
  await page.getByRole('button', { name: 'Simulate and sign arm' }).click();
  await page.getByText(/^Arm confirmed on local RPC:/).waitFor();
  const cli = async (...flags) => (await promisify(execFile)('npm', ['run', 'keeper', '--', resolve(root, 'keeper.json'), ...flags], { timeout: 22_000 })).stdout;
  const preflight = await cli('--once');
  assert.match(preflight, /Simulation passed; no send/);
  if (keeper) {
    await page.getByLabel('Keeper public key').fill(keeper.toBase58());
    await page.getByRole('button', { name: 'Preview owner approval' }).click();
    await page.getByText('Approved SOL trade sequence', { exact: true }).waitFor();
    const downloading = page.waitForEvent('download');
    await page.getByRole('button', { name: 'Sign and download approval' }).click();
    const file = resolve(root, 'test-approval.json');
    await (await downloading).saveAs(file);
    assert.match(await cli('--submit-approved', file), /Approved execution confirmed/);
  } else {
    assert.match(await cli('--once', '--send-local'), /Submitted; not confirmed/);
  }
  await page.locator('#status').getByText('Consumed', { exact: true }).waitFor();
  assert.match(await page.locator('#receipt').innerText(), /4000 lots/);
  if (video) await page.waitForTimeout(1600);
  await page.route(`${config.rpc}/`, async (route) => {
    const request = route.request().postDataJSON();
    if (request?.method === 'simulateTransaction') {
      const transaction = VersionedTransaction.deserialize(Buffer.from(request.params[0], 'base64'));
      if (transaction.message.staticAccountKeys.some((key) => key.equals(hawkeye))) {
        await route.fulfill({ json: { jsonrpc: '2.0', id: request.id, error: { code: -32000, message: 'Hawkeye unavailable for revoke regression' } } });
        return;
      }
    }
    await route.continue();
  });
  await page.reload();
  await page.getByRole('button', { name: 'Inspect local account' }).click();
  await page.getByText(/^Risk view unavailable\. Existing mandates can still be revoked/).waitFor();
  assert.equal(await page.getByRole('button', { name: 'Review exact mandate' }).isDisabled(), true);
  await page.getByRole('button', { name: 'Revoke rule' }).click();
  await page.getByText(/^Revoke confirmed on local RPC:/).waitFor();
  assert.equal(await page.locator('#status').innerText(), 'Revoked');
  await page.getByRole('link', { name: 'Evidence', exact: true }).click();
  await page.getByRole('heading', { name: 'Thin book: native match rolled back' }).waitFor();
  assert.deepEqual(errors, []);
  if (video) await page.waitForTimeout(3300);
  console.log(`Local browser arm, ${keeper ? 'approved handoff' : 'keeper submission'}, landed fill, owner revoke without Hawkeye, and evidence view verified.`);
} catch (error) {
  console.error(await page.locator('#notice').textContent(), await page.locator('#status').textContent(), errors);
  throw error;
} finally {
  await context.close();
  if (process.env.LOSSLE_CAPTURE && video) await video.saveAs(process.env.LOSSLE_CAPTURE);
  await browser.close();
}
