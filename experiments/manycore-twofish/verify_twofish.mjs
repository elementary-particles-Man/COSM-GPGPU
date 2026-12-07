// Independent public Twofish reference; synthetic data only. Specification: https://www.schneier.com/wp-content/uploads/2016/02/paper-twofish-paper.pdf
const Q=[[[8,1,7,13,6,15,3,2,0,11,5,9,14,12,10,4],[14,12,11,8,1,2,3,5,15,4,10,6,7,0,9,13],[11,10,5,14,6,13,9,0,12,8,15,3,2,4,7,1],[13,7,15,4,1,2,6,14,9,11,3,0,8,5,12,10]],[[2,8,11,13,15,7,6,14,3,1,9,4,0,10,12,5],[1,14,2,11,4,12,3,7,6,13,10,5,15,9,0,8],[4,12,7,5,1,6,9,10,0,14,13,8,2,11,3,15],[11,9,5,1,12,3,13,14,6,4,7,15,2,0,8,10]]];
const MDS=[[1,239,91,91],[91,239,239,1],[239,91,1,239],[239,1,239,91]];
const RS=[[1,164,85,135,90,88,219,158],[164,86,130,243,30,198,104,229],[2,161,252,193,71,174,61,25],[164,85,135,90,88,219,158,3]];
function q(n,x){let a=x>>>4,b=x&15;let c=a^b,d=a^((b>>>1)|((b&1)<<3))^((a<<3)&8);a=Q[n][0][c];b=Q[n][1][d];c=a^b;d=a^((b>>>1)|((b&1)<<3))^((a<<3)&8);return (Q[n][3][d]<<4)|Q[n][2][c];}
function mul(a,b,p){let r=0;for(let i=0;i<8;i++){if(b&1)r^=a;b>>>=1;a<<=1;if(a&256)a^=p;}return r;}
function byte(x,i){return (x>>>(i*8))&255;}
function pack(a){return a.reduce((v,b,i)=>(v|(b<<(8*i)))>>>0,0);}
function mixByte(x,i,L){if(L.length===4)x=q([1,0,0,1][i],x)^byte(L[3],i);if(L.length>=3)x=q([1,1,0,0][i],x)^byte(L[2],i);x=q([0,1,0,1][i],x)^byte(L[1],i);x=q([0,0,1,1][i],x)^byte(L[0],i);return q([1,0,1,0][i],x);}
function col(x,i){return pack(MDS.map(row=>mul(row[i],x,0x169)));}
function h(x,L){let z=0;for(let i=0;i<4;i++)z^=col(mixByte(byte(x,i),i,L),i);return z>>>0;}
function rol(x,n){return ((x<<n)|(x>>>(32-n)))>>>0;}
function ror(x,n){return rol(x,32-n);}
function schedule(key){if(![16,24,32].includes(key.length))throw Error("key length");let me=[],mo=[],s=[],k=[];for(let i=0;i<key.length;i+=8){let w=key.slice(i,i+8);me.push(pack(w.slice(0,4)));mo.push(pack(w.slice(4,8)));s.unshift(pack(RS.map(row=>row.reduce((v,c,j)=>v^mul(c,w[j],0x14d),0))));}for(let i=0;i<20;i++){let a=h((2*i)*0x01010101,me),b=rol(h((2*i+1)*0x01010101,mo),8);k.push((a+b)>>>0,rol((a+2*b)>>>0,9));}let t=Array.from({length:4},(_,i)=>Array.from({length:256},(_,x)=>col(mixByte(x,i,s),i))).flat();return [...k,...t];}
function block(words,m){let [a,b,c,d]=words.map((v,i)=>(v^m[i])>>>0);let g=x=>(m[40+byte(x,0)]^m[296+byte(x,1)]^m[552+byte(x,2)]^m[808+byte(x,3)])>>>0;for(let r=0;r<16;r+=2){let t=g(a),u=g(rol(b,8));c=ror(c^((t+u+m[8+2*r])>>>0),1);d=(rol(d,1)^((t+2*u+m[9+2*r])>>>0))>>>0;t=g(c);u=g(rol(d,8));a=ror(a^((t+u+m[10+2*r])>>>0),1);b=(rol(b,1)^((t+2*u+m[11+2*r])>>>0))>>>0;}return [c,d,a,b].map((x,i)=>(x^m[4+i])>>>0);}
function hex(words){return words.flatMap(x=>[0,1,2,3].map(i=>byte(x,i).toString(16).padStart(2,"0"))).join("");}
const kats=[[16,"9f589f5cf6122c32b6bfec2f2ae8c35a"],[24,"efa71f788965bd4453f860178fc19101"],[32,"57ff739d4dc92c1bd7fc01700cc8216f"]];
for(const [n,want] of kats){const got=hex(block([0,0,0,0],schedule(Array(n).fill(0))));if(got!==want)throw Error(n+': '+got);console.log(n+' byte zero KAT PASS');}
export {schedule,block,hex};
