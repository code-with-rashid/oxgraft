'use strict';

const { calcTotal } = require('./pricing');

class Cart {
  constructor(taxRate = 0.2) {
    this.taxRate = taxRate;
    this.items = [];
  }

  add(name, price, qty = 1) {
    this.items.push({ name, price, qty });
    return this;
  }

  total() {
    return calcTotal(this.items, this.taxRate);
  }
}

module.exports = { Cart };
