'use strict';

const pricing = require('./pricing');

function invoiceLines(order) {
  const lines = order.items.map((i) => `${i.name} x${i.qty} @ ${i.price.toFixed(2)}`);
  lines.push(`Subtotal incl. tax: ${pricing.calcTotal(order.items, order.taxRate).toFixed(2)}`);
  lines.push(`Total: ${pricing.calcTotalWithShipping(order.items, order.taxRate).toFixed(2)}`);
  return lines;
}

module.exports = { invoiceLines };
