mkdir -p out
adb install $(find apk -name '*.apk' | head -1)
adb logcat -c
(adb logcat -v time > out/logcat.txt &)
timeout 1200 node .github/phone/test.js > out/test.log 2>&1
echo "exit $?" >> out/test.log
cat out/test.log
