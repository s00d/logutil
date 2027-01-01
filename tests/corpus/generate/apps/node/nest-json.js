// The same logger of Nest with `json: true`, which has no colours and one object in a line
const { ConsoleLogger } = require('@nestjs/common');
const n = new ConsoleLogger('OrdersService', { logLevels: ['log', 'error', 'warn', 'debug'], json: true });
for (let i = 1; i <= 50; i++) {
  if (i % 10 === 0) n.error('charge failed', new Error(`payment ${i} declined`).stack);
  else if (i % 10 === 5) n.warn(`stock is low: ${i} left`);
  else if (i % 10 === 7) n.debug(`cache miss key=order:${i}`);
  else n.log(`order ${i} created`);
}
