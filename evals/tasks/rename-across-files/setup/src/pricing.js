'use strict';

/** Sum of price × quantity for every line, plus tax, rounded to cents. */
function calcTotal(items, taxRate) {
  const net = items.reduce((sum, item) => sum + item.price * item.qty, 0);
  return Math.round(net * (1 + taxRate) * 100) / 100;
}

/** calcTotal plus a flat shipping fee for orders under the free-shipping limit. */
function calcTotalWithShipping(items, taxRate, shipping = 4.95, freeOver = 50) {
  const total = calcTotal(items, taxRate);
  return total >= freeOver ? total : Math.round((total + shipping) * 100) / 100;
}

module.exports = { calcTotal, calcTotalWithShipping };
