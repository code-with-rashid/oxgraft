'use strict';

const test = require('node:test');
const assert = require('node:assert');
const { calcTotal, calcTotalWithShipping } = require('../src/pricing');
const { Cart } = require('../src/cart');
const { invoiceLines } = require('../src/invoice');

const items = [{ name: 'pen', price: 1.5, qty: 4 }, { name: 'pad', price: 3, qty: 2 }];

test('calcTotal adds tax', () => {
  assert.strictEqual(calcTotal(items, 0.2), 14.4);
});

test('shipping is added under the limit', () => {
  assert.strictEqual(calcTotalWithShipping(items, 0.2), 19.35);
});

test('cart and invoice use the same total', () => {
  const cart = new Cart(0.2).add('pen', 1.5, 4).add('pad', 3, 2);
  assert.strictEqual(cart.total(), 14.4);
  assert.match(invoiceLines({ items, taxRate: 0.2 }).join('\n'), /Subtotal incl\. tax: 14\.40/);
});
