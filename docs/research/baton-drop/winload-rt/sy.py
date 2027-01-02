import sys; sys.path.insert(0,'../re-950xl'); from lst import pdbsyms
S=sorted(pdbsyms('sym/winload.pdb'))
if __name__=='__main__':
    q=[int(a,16) for a in sys.argv[1:]]
    for a in q:
        L=[s for s in S if s[0]==a]; print(hex(a), [(n) for _,_,n in L] or ('nearest',[s for s in S if s[0]<=a][-1]))
