# Wire contracts

Protobuf definitions of the messages between client, control plane and relay. Fields are only
added; the number and name of a removed field become `reserved`; the receiver validates every
value that comes from outside.

`scripts/check-proto.sh` compiles them with `protoc`, and runs `buf lint` and `buf breaking` when
`buf` is installed. No code is generated from them yet: signalling currently uses JSON.
