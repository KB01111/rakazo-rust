// Hand-owned typed binary entry point. It survives `rust-anything refresh`; the generated
// wrappers stay in index.cjs. `Uint8Array -> Uint8Array`, one compact call per database page.
const native = require('./pkg/api_message_search_rs.js')

module.exports = {
  searchMessageTextRowsTyped: (input) => native.searchMessageTextRowsTyped(input),
}
