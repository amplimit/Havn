// The dashboard's English words for errors of lib/api.ts: the keys every language has.
const errors = {
  signedOut: "you are not signed in; reload the page to sign in again",
  forbidden: "you are not allowed to do this",
  unreachable: "the gateway is not reachable",
  failed: "request failed ({status})",
} as const;

export default errors;
