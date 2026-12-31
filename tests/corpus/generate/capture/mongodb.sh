i=mongo:8; pull $i
run mongodb $i --slowms 0 --profile 1
wait_log mongodb 'Waiting for connections'
in_ mongodb mongosh --quiet >/dev/null <<'J'
db.orders.insertMany([...Array(50).keys()].map(n => ({ n, customer: 'café №' + n })))
db.orders.find({ n: { $gt: 10 } }).toArray().length
db.orders.aggregate([{ $group: { _id: null, s: { $sum: '$n' } } }])
db.runCommand({ nope: 1 })
db.auth('mallory', 'wrong')
J
ver mongodb in_ mongodb mongod --version; finish mongodb; logs mongodb > "$OUT/mongodb.log"
