# Sourced by run.sh and serve.sh: builds the fake game and mod loaders,
# generates a fake mirror in $work/www for $base, and serves it on $port
# (the server's pid in $server_pid). Needs $here, $work, $port, $base
# and common.sh.

echo "== building fake game in $work"
mkdir -p "$work/classes" "$work/jars" "$work/natives/META-INF" "$work/www"
javac -d "$work/classes" "$here/fake-game/com/example/Lib.java" "$here/fake-game/net/minecraft/client/main/Main.java"
(cd "$work/classes" && jar cf "$work/jars/lib.jar" com && jar cf "$work/jars/client.jar" net)
mkdir -p "$work/lib2-classes"
javac -d "$work/lib2-classes" "$here/fake-game-lib2/com/example/Lib.java"
(cd "$work/lib2-classes" && jar cf "$work/jars/lib2.jar" com)
mkdir -p "$work/authlib-classes"
javac -d "$work/authlib-classes" "$here/fake-authlib/com/mojang/authlib/EnvironmentParser.java"
(cd "$work/authlib-classes" && jar cf "$work/jars/authlib.jar" com)
echo so > "$work/natives/libfake.so"
echo m > "$work/natives/META-INF/X.MF"
(cd "$work/natives" && jar cf "$work/jars/natives.jar" libfake.so META-INF)

echo "== building fake mod loaders"
mkdir -p "$work/loader-classes" "$work/patcher-classes"
javac -cp "$work/classes" -d "$work/loader-classes" \
    "$here/fake-loaders/fabric/net/fabricmc/loader/impl/launch/knot/KnotClient.java" \
    "$here/fake-loaders/neoforge/cpw/mods/bootstraplauncher/BootstrapLauncher.java"
javac -d "$work/patcher-classes" "$here"/fake-loaders/patcher/com/example/patcher/*.java
(cd "$work/loader-classes" && jar cf "$work/jars/fabric-loader.jar" net/fabricmc && jar cf "$work/jars/neoforge-universal.jar" cpw)
(cd "$work/patcher-classes" && jar cfe "$work/jars/patcher.jar" com.example.patcher.Patcher com/example/patcher/Patcher.class \
    && jar cf "$work/jars/patch-dep.jar" com/example/patcher/Dep.class)

echo "== generating mirror"
python3 -I "$here/make_mirror.py" "$(readlink -f "$(command -v java)")" "$work/www" "$base" "$work/jars"
python3 -I "$here/make_loaders.py" "$work/www" "$base" "$work/jars"
python3 -m http.server "$port" --bind 127.0.0.1 --directory "$work/www" >"$work/http.log" 2>&1 &
server_pid=$!
wait_for_server "$port" "$server_pid"

