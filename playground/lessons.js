// The playground's examples: for each language, short programs to read,
// run and change, in the order a beginner would meet the ideas.
export const LANGS = {
  python: {
    title: "Python", about: "CPython 3.12 with its standard library", program: "python", file: "/main.py", argv: ["python", "/main.py"], mode: "python", size: "25 MB",
    lessons: [
      ["Hello", `# Press Run (or Ctrl/Cmd-Enter). Change the text and run it again.
print("Hello, world!")
print("2 + 3 =", 2 + 3)
`],
      ["Variables and strings", `name = "Ada"
age = 36
print(f"{name} is {age} years old")
print(name.upper(), len(name), name[0], name[-1])
print("next year:", age + 1)
`],
      ["Lists and loops", `fruits = ["apple", "banana", "cherry"]
fruits.append("date")
for i, fruit in enumerate(fruits, start=1):
    print(i, fruit)

squares = [n * n for n in range(1, 6)]
print(squares, "sum:", sum(squares))
`],
      ["If and while", `n = 27
steps = 0
while n != 1:
    if n % 2 == 0:
        n = n // 2
    else:
        n = 3 * n + 1
    steps += 1
print("reached 1 after", steps, "steps")
`],
      ["Functions", `def fib(n):
    """The n-th Fibonacci number."""
    a, b = 0, 1
    for _ in range(n):
        a, b = b, a + b
    return a

print([fib(i) for i in range(12)])

def greet(name, greeting="Hello"):
    return f"{greeting}, {name}!"

print(greet("Grace"), greet("Linus", greeting="Hi"))
`],
      ["Dictionaries", `text = "the quick brown fox jumps over the lazy dog the end"
counts = {}
for word in text.split():
    counts[word] = counts.get(word, 0) + 1

for word, n in sorted(counts.items(), key=lambda kv: -kv[1])[:3]:
    print(word, n)
`],
      ["Classes", `class Account:
    def __init__(self, owner, balance=0):
        self.owner = owner
        self.balance = balance

    def deposit(self, amount):
        if amount <= 0:
            raise ValueError("deposit must be positive")
        self.balance += amount
        return self

    def __repr__(self):
        return f"Account({self.owner!r}, {self.balance})"

acct = Account("Ada").deposit(100).deposit(50)
print(acct)
try:
    acct.deposit(-5)
except ValueError as e:
    print("error:", e)
`],
      ["Standard library", `import json, math, datetime, collections

print(math.pi, math.sqrt(2))
print(datetime.date.today().isoformat())
data = json.loads('{"langs": ["python", "ruby", "js"]}')
print(json.dumps(data, indent=2))
print(collections.Counter("mississippi").most_common(2))
`],
      ["Input", `# Type lines in the Input box below, then Run.
import sys
lines = sys.stdin.read().splitlines()
print(len(lines), "lines")
for line in lines:
    print(line[::-1])
`, "hello\nworld\n"],
    ],
  },
  ruby: {
    title: "Ruby", about: "CRuby 3.4 with its standard library (no gems)", program: "ruby", file: "/main.rb", argv: ["ruby", "--disable-gems", "/main.rb"], mode: "ruby", size: "36 MB",
    lessons: [
      ["Hello", `# Press Run (or Ctrl/Cmd-Enter). Change the text and run it again.
puts "Hello, world!"
puts "2 + 3 = #{2 + 3}"
`],
      ["Variables and strings", `name = "Ada"
age = 36
puts "#{name} is #{age} years old"
puts name.upcase, name.length, name[0], name.reverse
puts "next year: #{age + 1}"
`],
      ["Arrays and blocks", `fruits = %w[apple banana cherry]
fruits << "date"
fruits.each_with_index { |fruit, i| puts "#{i + 1} #{fruit}" }

squares = (1..5).map { |n| n * n }
puts squares.inspect, "sum: #{squares.sum}"
puts squares.select(&:even?).inspect
`],
      ["If and while", `n = 27
steps = 0
until n == 1
  n = n.even? ? n / 2 : 3 * n + 1
  steps += 1
end
puts "reached 1 after #{steps} steps"
`],
      ["Methods", `def fib(n)
  a, b = 0, 1
  n.times { a, b = b, a + b }
  a
end

puts (0...12).map { |i| fib(i) }.inspect

def greet(name, greeting: "Hello")
  "#{greeting}, #{name}!"
end

puts greet("Grace"), greet("Matz", greeting: "Hi")
`],
      ["Hashes and symbols", `text = "the quick brown fox jumps over the lazy dog the end"
counts = Hash.new(0)
text.split.each { |word| counts[word] += 1 }

counts.sort_by { |_, n| -n }.first(3).each { |word, n| puts "#{word} #{n}" }
person = { name: "Ada", langs: [:ruby, :python] }
puts person[:name], person[:langs].inspect
`],
      ["Classes", `class Account
  attr_reader :owner, :balance

  def initialize(owner, balance = 0)
    @owner = owner
    @balance = balance
  end

  def deposit(amount)
    raise ArgumentError, "deposit must be positive" unless amount.positive?
    @balance += amount
    self
  end

  def to_s = "Account(#{owner}, #{balance})"
end

acct = Account.new("Ada").deposit(100).deposit(50)
puts acct
begin
  acct.deposit(-5)
rescue ArgumentError => e
  puts "error: #{e.message}"
end
`],
      ["Standard library", `require "json"
require "set"
require "date"
require "time"

data = JSON.parse('{"langs": ["ruby", "python", "js"]}')
puts JSON.pretty_generate(data)
puts Set.new([3, 1, 3, 2]).sort.inspect
puts Date.new(2026, 12, 25).strftime("%A %-d %B %Y")
puts Time.at(0).utc.iso8601
puts Math.sqrt(2).round(4)
`],
      ["Input", `# Type lines in the Input box below, then Run.
lines = STDIN.read.lines(chomp: true)
puts "#{lines.size} lines"
lines.each { |line| puts line.reverse }
`, "hello\nworld\n"],
    ],
  },
  javascript: {
    title: "JavaScript", about: "QuickJS-ng 0.18 (the language, plus print, console.log and the std and os modules; no DOM)", program: "qjs", file: "/main.js", argv: ["qjs", "--std", "/main.js"], mode: "javascript", size: "1.5 MB",
    lessons: [
      ["Hello", `// Press Run (or Ctrl/Cmd-Enter). Change the text and run it again.
console.log("Hello, world!");
console.log("2 + 3 =", 2 + 3);
`],
      ["Variables and strings", `const name = "Ada";
let age = 36;
console.log(\`\${name} is \${age} years old\`);
console.log(name.toUpperCase(), name.length, name[0], name.at(-1));
age += 1;
console.log("next year:", age);
`],
      ["Arrays and loops", `const fruits = ["apple", "banana", "cherry"];
fruits.push("date");
for (const [i, fruit] of fruits.entries()) console.log(i + 1, fruit);

const squares = [1, 2, 3, 4, 5].map((n) => n * n);
console.log(squares.join(", "), "sum:", squares.reduce((a, b) => a + b, 0));
console.log(squares.filter((n) => n % 2 === 0).join(", "));
`],
      ["If and while", `let n = 27, steps = 0;
while (n !== 1) {
  if (n % 2 === 0) n = n / 2;
  else n = 3 * n + 1;
  steps++;
}
console.log("reached 1 after", steps, "steps");
`],
      ["Functions", `function fib(n) {
  let [a, b] = [0, 1];
  for (let i = 0; i < n; i++) [a, b] = [b, a + b];
  return a;
}
console.log(Array.from({ length: 12 }, (_, i) => fib(i)).join(" "));

const greet = (name, greeting = "Hello") => \`\${greeting}, \${name}!\`;
console.log(greet("Grace"), greet("Brendan", "Hi"));
`],
      ["Objects and Maps", `const text = "the quick brown fox jumps over the lazy dog the end";
const counts = new Map();
for (const word of text.split(" ")) counts.set(word, (counts.get(word) ?? 0) + 1);

for (const [word, n] of [...counts].sort((a, b) => b[1] - a[1]).slice(0, 3)) console.log(word, n);
const person = { name: "Ada", langs: ["js", "python"] };
console.log(JSON.stringify(person, null, 2));
`],
      ["Classes", `class Account {
  #balance = 0;
  constructor(owner) { this.owner = owner; }
  deposit(amount) {
    if (amount <= 0) throw new RangeError("deposit must be positive");
    this.#balance += amount;
    return this;
  }
  toString() { return \`Account(\${this.owner}, \${this.#balance})\`; }
}

const acct = new Account("Ada").deposit(100).deposit(50);
console.log(String(acct));
try { acct.deposit(-5); } catch (e) { console.log("error:", e.message); }
`],
      ["Promises", `const sleep = (ms) => new Promise((resolve) => os.setTimeout(resolve, ms));

async function main() {
  for (const word of ["ready", "set", "go"]) {
    await sleep(200);
    console.log(word);
  }
  const results = await Promise.all([1, 2, 3].map(async (n) => n * 10));
  console.log(results.join(", "));
}
main();
`],
      ["Input", `// Type lines in the Input box below, then Run.
const lines = std.in.readAsString().split("\\n").filter(Boolean);
console.log(lines.length, "lines");
for (const line of lines) console.log([...line].reverse().join(""));
`, "hello\nworld\n"],
    ],
  },
};
